//! Compiler signatures for the math-linalg **construction** builtins
//! (math-linalg α, task 4179) — the frozen §3 contract.
//!
//! Holds the single source of truth for the construction-builtin name family
//! ([`MATH_CONSTRUCTION_NAMES`]), the name-only classification predicate
//! ([`is_math_typed_fn`], mirroring `units::is_geometry_query`), and the
//! shape-dependent result-type resolver ([`math_fn_result_type`]).
//!
//! Unlike the name-only `geometry_query_result_type`, `math_fn_result_type`
//! takes `&[CompiledExpr]` because the construction builtins' return *shape*
//! (the `n` of a `Vector{n}` / `Tensor{rank,n}`) is recovered from the COMPILED
//! ARGUMENT STRUCTURE — list length from a `CompiledExprKind::ListLiteral`, the
//! literal value from `CompiledExprKind::Literal(Value::Int)` — since
//! `Type::List` carries no length.
//!
//! Wired into `expr.rs::resolve_function_overload`'s `NoUserFunctions` ladder
//! (the `is_math_typed_fn` arm) in step-14. The family is pinned disjoint from
//! the geometry / dynamics families by the `units.rs` disjointness tests.

use reify_core::{
    Diagnostic, DiagnosticCode, DiagnosticLabel, DimensionVector, Rational, SourceSpan, Type,
};
use reify_ir::{CompiledExpr, CompiledExprKind, Value};

/// The complete set of math-linalg **construction** builtin names recognised
/// by the compiler. Single source of truth — imported into the `units.rs` test
/// module to pin disjointness from the geometry / dynamics families.
///
/// Case-sensitive: Reify function names are snake_case. (The §3 operation /
/// function names live in the sibling [`MATH_OPERATION_NAMES`] slice — task
/// 4182 δ — NOT in this construction-only slice.)
///
/// **`point3`/`point2` (task 5344).** The point twins live HERE, alongside
/// `vec3`/`vec2`, rather than in the construction-datum vocabulary
/// (`units::datum_constructor_result_type`). They are one eval line apart —
/// `"point3" => construct_point_or_vector(args, 3, true)` sits directly above
/// `"vec3" => construct_point_or_vector(args, 3, false)` in
/// `reify-stdlib/src/geometry.rs` — same helper, same arity, one bool apart, and
/// both carry the argument-DEPENDENT quantity slot that needs this args-aware
/// resolver shape. Splitting the twins across two families would contradict
/// one-vocabulary-one-resolver; `units.rs`'s
/// `builtin_name_families_are_pairwise_disjoint` pins that the datum
/// resolver does not also claim them.
pub const MATH_CONSTRUCTION_NAMES: &[&str] = &[
    "vec", "matrix", "diag", "identity", "vec3", "vec2", "point3", "point2",
];

/// The complete set of math-linalg **operation / function** builtin names
/// recognised by the compiler (task 4182 δ, the §3 operation family). Sibling
/// to [`MATH_CONSTRUCTION_NAMES`] — kept as a SEPARATE slice so α's
/// construction-only contract (`math_construction_names_are_exactly_the_eight`)
/// stays valid; [`is_math_typed_fn`] ORs the two. Single source of truth —
/// imported into the `units.rs` test module to pin disjointness from the five
/// geometry families, the dynamics-query family, AND the construction family.
///
/// Membership is the task-4182 pre-1 frozen set: every §3 operation name that
/// currently DRIFTS to the first-arg default (all are pure eval-builtins with
/// no pub-fn signature). §1.2 trig is deliberately EXCLUDED — it is not in the
/// §3 table this leaf implements; see esc-4182-74 for the (latent) trig
/// compile-time-typing gap surfaced by the probe. One later member: `vector`,
/// direction-typing C5's named `Direction -> Vector3<Dimensionless>` conversion.
///
/// Case-sensitive snake_case, mirroring [`MATH_CONSTRUCTION_NAMES`].
pub const MATH_OPERATION_NAMES: &[&str] = &[
    // scalar / element-wise
    "sqrt",
    "abs",
    "sign",
    "pow",
    "min",
    "max",
    "clamp",
    "lerp",
    // vector ops
    "dot",
    "cross",
    "normalize",
    "vector",
    "magnitude",
    "outer",
    // matrix ops
    "determinant",
    "inverse",
    "transpose",
    "trace",
    // spectral
    "eigenvalues",
    "complex_eigenvalues",
    // complex
    "complex",
    "real",
    "imag",
    "conjugate",
    "complex_magnitude",
    "phase",
    "arg",
];

/// The complete set of §1.2 trig/transcendental builtin names recognised by
/// the compiler (task 4352). Sibling to [`MATH_CONSTRUCTION_NAMES`] and
/// [`MATH_OPERATION_NAMES`] — kept as a SEPARATE slice so the construction
/// exact-set contract (`math_construction_names_are_exactly_the_eight`) and the
/// operation exact-set contract (`math_operation_names_are_exactly_the_frozen_set`)
/// both stay valid; [`is_math_typed_fn`] ORs all three. Single source of truth
/// — imported into the `units.rs` test module to pin disjointness from every
/// other name family.
///
/// Frozen at EXACTLY the 9 task-4352 §1.2 names. log10/sinh/cosh/tanh also
/// drift to the first-arg default but are out of scope (deferred), mirroring
/// how task-4182 froze its 26 §3 names and left trig out.
///
/// That deferral has an owner: #6003 (registry τ1) registers
/// floor/ceil/round/log10/remap/sinh/cosh/tanh as builtin-signature rows and
/// deletes this paragraph when it lands. The class is already machine-visible
/// in `unresolved_function::EVAL_DEFERRED_BUILTIN_NAMES` under that same owner
/// cite, so read the manifest rather than this prose for which names ride the
/// first-arg fallback today — prose drifts, and the manifest is pinned by
/// `eval_deferred_manifest_contains_the_known_deferred_names`.
///
/// Case-sensitive snake_case, mirroring the sibling slices.
pub const MATH_TRANSCENDENTAL_NAMES: &[&str] = &[
    // forward trig (accept ANGLE-or-Real, return dimensionless Scalar ratio)
    "sin", "cos", "tan",
    // inverse trig (accept dimensionless Real, return Angle Scalar)
    "asin", "acos", "atan", "atan2",
    // exponential / logarithm (accept dimensionless Real, return dimensionless)
    "exp", "log",
];

/// Is `name` a math-linalg builtin the compiler types via [`math_fn_result_type`]?
/// Name-only classification, mirroring `units::is_geometry_query` (a `.contains`
/// over the single-source-of-truth slices). Recognises the construction family
/// ([`MATH_CONSTRUCTION_NAMES`]), the operation family ([`MATH_OPERATION_NAMES`],
/// task 4182 δ), and the trig/transcendental family ([`MATH_TRANSCENDENTAL_NAMES`],
/// task 4352). Case-sensitive.
pub(crate) fn is_math_typed_fn(name: &str) -> bool {
    MATH_CONSTRUCTION_NAMES.contains(&name)
        || MATH_OPERATION_NAMES.contains(&name)
        || MATH_TRANSCENDENTAL_NAMES.contains(&name)
}

/// The forward-trig names whose argument dimension
/// [`check_forward_trig_arg_dimensions`] polices.
const FORWARD_TRIG_NAMES: &[&str] = &["sin", "cos", "tan"];

/// Rejects a `sin`/`cos`/`tan` argument typed as a dimensioned `Scalar` other
/// than `Angle`, pushing one `ArgTypeMismatch` Error at the call span.
///
/// `Angle`, dimensionless and `Int` arguments pass, mirroring the `Some` arms
/// of `reify_stdlib::helpers::trig_input`; eval turns every other scalar
/// dimension into `Value::Undef`, so this rejects statically only what already
/// fails at runtime. Unresolved arguments (`Error`, `TypeParam`, `ScalarParam`)
/// pass, and so does every non-`Scalar` type: this checks dimension, not kind.
///
/// Like `check_builtin_arg_types` and `check_relation_arg_types`, it only
/// pushes diagnostics and never changes the call's result type.
///
/// The other transcendental names are deliberately unchecked here. Their owners
/// are recorded in `docs/legibility/design-invariants.md` (D7), and the
/// scope-fence tests in
/// `crates/reify-compiler/tests/harness_constructor_typing/math_transcendental_signatures.rs`
/// pin them.
pub(crate) fn check_forward_trig_arg_dimensions(
    name: &str,
    compiled_args: &[CompiledExpr],
    call_span: SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if !FORWARD_TRIG_NAMES.contains(&name) {
        return;
    }
    let Some(arg) = compiled_args.first() else {
        // Call is short — arity errors are handled elsewhere; a missing arg is
        // not a dimension mismatch.
        return;
    };

    match &arg.result_type {
        // Gradualism: poison and unresolved types pass silently, as in
        // `check_builtin_arg_types` and `check_relation_arg_types`.
        Type::Error | Type::TypeParam(_) | Type::ScalarParam(_) => {}

        // Mirrors `trig_input`'s `Value::Int` arm.
        Type::Int => {}

        // Bare radians (dimensionless) or a true `Angle` — both accepted.
        Type::Scalar { dimension }
            if dimension.is_dimensionless() || *dimension == DimensionVector::ANGLE => {}

        // Any OTHER dimensioned scalar: a definite static mismatch — eval
        // would Undef here.
        other @ Type::Scalar { .. } => {
            emit_trig_dimension_mismatch(name, other, call_span, diagnostics);
        }

        // Every other `Type` variant (Bool, Geometry, Vector, List, …) passes
        // silently: this checks dimension, not kind.
        _ => {}
    }
}

/// Emit the single `ArgTypeMismatch` error for a forward-trig argument whose
/// dimension is neither `Angle` nor dimensionless.
///
/// Reuses the EXISTING [`DiagnosticCode::ArgTypeMismatch`] rather than minting a
/// new code: the `E_ArgDimension` taxonomy is #6943's chartered ruling
/// (builtin-signature-registry INV-SF-6) and inventing it here would pre-empt it.
/// Construction and wording mirror `relation_signatures::emit_unit_mismatch`, so
/// this family's diagnostics read identically to the geometric-relation family's.
fn emit_trig_dimension_mismatch(
    name: &str,
    actual: &Type,
    call_span: SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let msg = format!("{name}: argument expects Angle or dimensionless, got {actual}");
    let label = format!("expected Angle or dimensionless, got {actual}");
    diagnostics.push(
        Diagnostic::error(msg)
            .with_code(DiagnosticCode::ArgTypeMismatch)
            .with_label(DiagnosticLabel::new(call_span, label)),
    );
}

/// A math builtin whose result dimension has an exponent outside `Rational`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResultDimensionOverflow;

/// Result type for a math-linalg construction builtin, derived from the
/// compiled argument structure.
///
/// The return *shape* (`n`) is recovered from the COMPILED ARGUMENT STRUCTURE,
/// not from the arg's `result_type` (which, being a `Type::List`, carries no
/// length): list length from a `CompiledExprKind::ListLiteral`, the literal
/// value from `CompiledExprKind::Literal(Value::Int)`. The quantity slot is the
/// element's `result_type` (or `Type::dimensionless_scalar()` for the dimensionless `identity`).
///
/// **CRITICAL (D7)**: when the shape is not statically determinable (a
/// non-literal arg — e.g. a `ValueRef`), this degrades to the correct `Vector`
/// / `Tensor` *variant* with a best-effort `n`, recovering the quantity from a
/// `Type::List` element where possible. It NEVER returns the first-arg
/// `Type::List` / `Type::Int`: the eval'd value is a `Value::Vector` /
/// `Value::Tensor`, and `value_type_kind_matches(Value::Vector, Type::List)` is
/// false, so a List fallback would raise a runtime `TypeKindMismatch`.
///
/// The fixed-`n` constructors (`vec3`/`vec2`, `point3`/`point2`) take `n` from
/// the NAME and only the quantity slot from the args — the same
/// argument-DEPENDENT quantity governed by the "Point / Vector quantity-slot
/// convention" in `reify_core::ty`, which is why they need this args-aware
/// shape rather than the name-only one.
///
/// Only reached for names in the three slices (the caller gates on
/// [`is_math_typed_fn`]); the `_` arm is therefore unreachable in practice and
/// returns a harmless `Type::dimensionless_scalar()`.
///
/// `Err(ResultDimensionOverflow)` when a dimension-combining builtin (`sqrt`,
/// `dot`, `cross`, `outer`, `determinant`, `inverse`) would give its result an
/// exponent that does not fit `Rational`; the caller reports it on the call.
pub(crate) fn math_fn_result_type(
    name: &str,
    args: &[CompiledExpr],
) -> Result<Type, ResultDimensionOverflow> {
    let first = args.first();
    Ok(match name {
        // `vec(list)` → Vector{n, quantity}.
        "vec" => {
            let (n, quantity) = first.map_or((0, Type::dimensionless_scalar()), list_shape);
            Type::Vector {
                n,
                quantity: Box::new(quantity),
            }
        }
        // The four FIXED-`n` component constructors, collapsed into one arm
        // because eval collapses them too: all four are
        // `construct_point_or_vector(args, n, is_point)` in
        // reify-stdlib/src/geometry.rs:936 — same helper, same arity, differing
        // only in `n` and one bool.
        //   vec3(x,y,z)   → Vector{n:3, quantity}
        //   vec2(x,y)     → Vector{n:2, quantity}
        //   point3(x,y,z) → Point {n:3, quantity}
        //   point2(x,y)   → Point {n:2, quantity}
        // `n` is fixed from the NAME; the quantity slot is the one the variadic
        // scalar components agree on, via `homogeneous_quantity` — the same rule
        // `list_shape` / `matrix_shape` apply, reached inline here because this
        // arm routes through neither.
        //
        // The point twins also make the VALUE constructor agree with the
        // same-named TYPE constructor: `Type::point3(q)` is an established
        // `reify_core` helper for `Type::Point { n: 3, quantity: q }`, so
        // `point3` already means this in type position (e.g.
        // `closest_point`/`centroid` resolve to `Type::point3(Type::length())`
        // in `units.rs`).
        "vec3" | "vec2" | "point3" | "point2" => {
            let n = if name.ends_with('3') { 3 } else { 2 };
            let quantity = Box::new(homogeneous_quantity(args.iter().map(|a| &a.result_type)));
            if name.starts_with("point") {
                Type::Point { n, quantity }
            } else {
                Type::Vector { n, quantity }
            }
        }
        // `diag(list)` → N×N Tensor (same N/quantity recovery as `vec`).
        "diag" => {
            let (n, quantity) = first.map_or((0, Type::dimensionless_scalar()), list_shape);
            Type::Tensor {
                rank: 2,
                n,
                quantity: Box::new(quantity),
            }
        }
        // `matrix(rows)` → rank-2 Tensor; n = column count from a depth-2 list.
        // D5: an M×N matrix projects to `n = column count`; the row count M is
        // intentionally DISCARDED (`Type::Tensor` carries a single `n`). Future
        // consumers reading `Type::Tensor.n` must NOT assume a square N×N matrix.
        "matrix" => {
            let (n, quantity) = first.map_or((0, Type::dimensionless_scalar()), matrix_shape);
            Type::Tensor {
                rank: 2,
                n,
                quantity: Box::new(quantity),
            }
        }
        // `identity(n: Int)` → N×N dimensionless Tensor (quantity = Real).
        "identity" => {
            let n = match first.map(|a| &a.kind) {
                Some(CompiledExprKind::Literal(Value::Int(v))) if *v >= 1 => *v as usize,
                // Non-literal / non-Int / non-positive: best-effort n, but STILL
                // a Tensor variant (never the first-arg Int) — D7.
                _ => 0,
            };
            Type::Tensor {
                rank: 2,
                n,
                quantity: Box::new(Type::dimensionless_scalar()),
            }
        }

        // ── §3 operation family (task 4182 δ) ────────────────────────────────
        // Scalar / element-wise fns.

        // `sqrt` halves the dimension exponents (`Q^(1/2)`); a dimensionless
        // result routes back to `Type::dimensionless_scalar()` (not `Scalar{DIMENSIONLESS}`) so the
        // cell type matches the eval `Value::Real`.
        "sqrt" => {
            let dim = first.map_or(DimensionVector::DIMENSIONLESS, |a| {
                arg_dimension(&a.result_type)
            });
            scalar_or_real(dim.checked_root(2).ok_or(ResultDimensionOverflow)?)
        }
        // `abs` is identity over the arg type, EXCEPT it strips a `Complex<Inner>`
        // to its inner type (|z| of a complex is the real magnitude).
        "abs" => match first.map(|a| &a.result_type) {
            Some(Type::Complex(inner)) => (**inner).clone(),
            Some(t) => t.clone(),
            None => Type::dimensionless_scalar(),
        },
        // `sign` is dimensionless (±1); `pow` is pinned to Real (PRD §3 footnote).
        "sign" | "pow" => Type::dimensionless_scalar(),
        // `clamp` / `lerp` are identity over the first arg's type, PRESERVING its
        // kind (Real stays Real, Scalar stays Scalar) — cloning the type rather
        // than rebuilding a Scalar avoids the Real→Scalar{DIMENSIONLESS} kind
        // drift that would diverge from eval.
        "clamp" | "lerp" => first
            .map(|a| a.result_type.clone())
            .unwrap_or(Type::dimensionless_scalar()),
        // `min` / `max` — two distinct forms:
        //   REDUCE: arg0 is Type::Field{codomain} → returns the scalar that
        //     eval's compute_extremum yields for that codomain (mirrors
        //     field_reductions.rs::wrap_codomain + magnitude_codomain).
        //   COMBINE: arg0 is a scalar → kind-preserving identity (Real→Real,
        //     Scalar<Q>→Scalar<Q>), matching the n-ary scalar min/max.
        // The discriminator (arg0 is Field vs not) matches lib.rs:420-431 where
        // eval dispatches to compute_extremum only for Value::Field args.
        "min" | "max" => match first.map(|a| &a.result_type) {
            Some(Type::Field { codomain, .. }) => reduce_field_codomain(codomain),
            Some(t) => t.clone(),
            None => Type::dimensionless_scalar(),
        },

        // Vector ops.
        // `dot` multiplies the operand quantity dimensions → a scalar (Real iff
        // both dimensionless).
        "dot" => scalar_or_real(
            arg_vector_quantity(args, 0)
                .checked_mul(&arg_vector_quantity(args, 1))
                .ok_or(ResultDimensionOverflow)?,
        ),
        // `cross` stays a 3-vector whose quantity is Q1·Q2.
        "cross" => Type::Vector {
            n: 3,
            quantity: Box::new(scalar_or_real(
                arg_vector_quantity(args, 0)
                    .checked_mul(&arg_vector_quantity(args, 1))
                    .ok_or(ResultDimensionOverflow)?,
            )),
        },
        // `normalize` is dimensionless and preserves N (degrade n→0 if unknown,
        // but STILL a Vector variant — never the first-arg type, D7). A
        // Direction is already unit: normalize is its identity (direction C6).
        "normalize" => match first.map(|a| &a.result_type) {
            Some(Type::Direction) => Type::Direction,
            _ => Type::Vector {
                n: first.map_or(0, |a| vector_n(&a.result_type)),
                quantity: Box::new(Type::dimensionless_scalar()),
            },
        },
        // `vector(d)` is direction-typing C5's conversion; its codomain does not
        // depend on the argument (a non-Direction argument is diagnosed by
        // `direction_operators::check_math_direction_operands`).
        "vector" => Type::vec3(Type::dimensionless_scalar()),
        // `magnitude` collapses a vector to its quantity scalar.
        "magnitude" => scalar_or_real(arg_vector_quantity(args, 0)),
        // `outer` is a rank-2 Tensor; n = column count = second-arg N (degrade
        // →0 if unknown), quantity = Q1·Q2. NEVER the first-arg Vector type (D7).
        "outer" => Type::Tensor {
            rank: 2,
            n: args.get(1).map_or(0, |a| vector_n(&a.result_type)),
            quantity: Box::new(scalar_or_real(
                arg_vector_quantity(args, 0)
                    .checked_mul(&arg_vector_quantity(args, 1))
                    .ok_or(ResultDimensionOverflow)?,
            )),
        },

        // Matrix ops (read {n, quantity} from a rank-2 `Tensor` or a user-facing
        // `Matrix`). The `determinant(AffineMap)→Real` row is served upstream by
        // `affine_map_algebra_result_type` (runs before this arm), so the args
        // reaching here are only Tensor/Matrix.
        //
        // `determinant` of an N×N matrix scales as Q^N. N is read from the
        // matrix shape; an N beyond `i16`, or a Q^N that does not fit `Rational`,
        // is a result-dimension overflow, the same rule eval applies. A
        // dimensionless result routes back to Real.
        //
        // Kind-preserving degrade (D7): when the matrix shape N is NOT statically
        // known (`arg_matrix_n` degrades to 0 — a non-Tensor/Matrix arg or a
        // shape-erased `Tensor{n:0}` from `matrix(non_literal_rows)`) but the
        // quantity IS dimensioned, `Q.pow(0)` collapses to DIMENSIONLESS and
        // `scalar_or_real` would route to `Type::dimensionless_scalar()` — a KIND flip, since eval
        // operates on the concrete matrix and yields a dimensioned
        // `Value::Scalar<Q^N>` (risking a runtime `TypeKindMismatch`). Unlike the
        // other dim-changing arms (dot / magnitude / inverse), determinant's
        // Scalar-vs-Real choice depends on N, so an unknown N must NOT silently
        // demote the kind: carry the un-powered Q as a best-effort dimension
        // (correct KIND; the exponent is unrecoverable without N) rather than Real.
        "determinant" => {
            let q = arg_matrix_quantity(args, 0);
            let n = arg_matrix_n(args, 0);
            if n == 0 && !q.is_dimensionless() {
                Type::Scalar { dimension: q }
            } else {
                let power = i16::try_from(n)
                    .ok()
                    .and_then(|n| q.checked_pow_rational(Rational::new(n, 1)));
                scalar_or_real(power.ok_or(ResultDimensionOverflow)?)
            }
        }
        // `inverse` negates the quantity dimension (Q⁻¹) and preserves the shape.
        // ALWAYS a rank-2 Tensor variant — never the first-arg type (D7).
        "inverse" => Type::Tensor {
            rank: 2,
            n: arg_matrix_n(args, 0),
            quantity: Box::new(scalar_or_real(
                DimensionVector::DIMENSIONLESS
                    .checked_div(&arg_matrix_quantity(args, 0))
                    .ok_or(ResultDimensionOverflow)?,
            )),
        },
        // `transpose` preserves shape + quantity: identity over a statically
        // shaped matrix; otherwise degrade to a rank-2 Tensor variant (never the
        // first-arg type, D7).
        "transpose" => match first.map(|a| &a.result_type) {
            Some(t @ (Type::Tensor { .. } | Type::Matrix { .. })) => t.clone(),
            _ => Type::Tensor {
                rank: 2,
                n: arg_matrix_n(args, 0),
                quantity: Box::new(scalar_or_real(arg_matrix_quantity(args, 0))),
            },
        },
        // `trace` sums the diagonal → a single quantity scalar.
        "trace" => scalar_or_real(arg_matrix_quantity(args, 0)),

        // Spectral ops. The eigenvalues of a matrix carry the matrix's quantity
        // (a dimensionless matrix → dimensionless eigenvalues, routed to Real).
        // The result KIND is a `List` — NEVER the first-arg Tensor — so the
        // eval'd `Value::List` matches under `value_type_kind_matches` (D7).
        //
        // `eigenvalues` → List(Scalar<Q>) (real spectrum).
        "eigenvalues" => Type::List(Box::new(scalar_or_real(arg_matrix_quantity(args, 0)))),
        // `complex_eigenvalues` → List(Complex<Q>) (general/complex spectrum).
        "complex_eigenvalues" => Type::List(Box::new(Type::Complex(Box::new(scalar_or_real(
            arg_matrix_quantity(args, 0),
        ))))),

        // Complex fns.
        // `complex(re, im)` wraps the operand type in Complex (Complex<Real> for
        // Real operands — arg0's type is cloned verbatim, preserving the
        // Real-vs-Scalar kind).
        "complex" => Type::Complex(Box::new(
            first
                .map(|a| a.result_type.clone())
                .unwrap_or(Type::dimensionless_scalar()),
        )),
        // `real` / `imag` / `complex_magnitude` collapse a Complex to its inner
        // quantity scalar (degrade to a scalar carrying the arg's dimension when
        // the arg is not a Complex).
        "real" | "imag" | "complex_magnitude" => complex_inner_or_scalar(first),
        // `conjugate` is identity over the operand type (conj of a Complex is a
        // Complex; conj of a real is itself) — clone verbatim, preserving kind.
        "conjugate" => first
            .map(|a| a.result_type.clone())
            .unwrap_or(Type::dimensionless_scalar()),
        // `phase` / `arg` return an Angle (Scalar{ANGLE}) regardless of operand.
        "phase" | "arg" => Type::angle(),

        // ── §1.2 trig / transcendental family (task 4352) ────────────────────
        // All returns are arg-INDEPENDENT — matching eval exactly:
        //   sin/cos/tan: accept ANGLE-or-Real, always return a dimensionless
        //     Scalar ratio (trig.rs:9-17; eval `Value::Real`). Defensive-only
        //     arm: it equals the `_ => dimensionless_scalar()` fallback below, so
        //     no test can distinguish removal — like the `sign | pow` arm, it
        //     states the intent and pins the contract against a future change to
        //     `_`.
        //   exp/log: accept dimensionless Real, return dimensionless
        //     (numeric.rs:41-43). Same defensive-only note as sin/cos/tan.
        //   asin/acos/atan/atan2: accept dimensionless Real, return Scalar{ANGLE}
        //     (trig.rs:20-35). LOAD-BEARING: without this arm they hit
        //     `_ => dimensionless_scalar()`, which is wrong (ANGLE ≠ DIMENSIONLESS).
        // Mirrors the existing fixed arms `sign | pow => dimensionless_scalar()`
        // (line ~203) and `phase | arg => angle()` (above) in design and rationale.
        "sin" | "cos" | "tan" | "exp" | "log" => Type::dimensionless_scalar(),
        "asin" | "acos" | "atan" | "atan2" => Type::angle(),

        _ => Type::dimensionless_scalar(),
    })
}

/// The quantity dimension of a `Vector` or `Point` operand (its `quantity`
/// Scalar's dimension, or `DIMENSIONLESS` for a `Real`/unknown quantity or
/// a non-Vector/non-Point type).
fn vector_quantity_dimension(t: &Type) -> DimensionVector {
    match t {
        Type::Vector { quantity, .. } => arg_dimension(quantity),
        Type::Point { quantity, .. } => arg_dimension(quantity),
        _ => DimensionVector::DIMENSIONLESS,
    }
}

/// The vector quantity dimension of `args[i]` (or `DIMENSIONLESS` if absent).
fn arg_vector_quantity(args: &[CompiledExpr], i: usize) -> DimensionVector {
    args.get(i).map_or(DimensionVector::DIMENSIONLESS, |a| {
        vector_quantity_dimension(&a.result_type)
    })
}

/// The element count `n` of a `Vector` operand, or `0` when not statically
/// known (the D7 degrade — the result still uses the correct VARIANT with a
/// best-effort `n`).
fn vector_n(t: &Type) -> usize {
    match t {
        Type::Vector { n, .. } => *n,
        _ => 0,
    }
}

/// The per-dimension element count `n` of a matrix-like operand — a rank-2
/// `Tensor{n}` (what the `matrix`/`diag`/`identity` constructors produce) or a
/// user-facing `Matrix{n}` (column count). `0` when not a statically-shaped
/// matrix (the D7 degrade — the result still uses the correct VARIANT).
fn matrix_n(t: &Type) -> usize {
    match t {
        Type::Tensor { n, .. } | Type::Matrix { n, .. } => *n,
        _ => 0,
    }
}

/// The shape `n` of the matrix-like `args[i]` (or `0` if absent / not a matrix).
fn arg_matrix_n(args: &[CompiledExpr], i: usize) -> usize {
    args.get(i).map_or(0, |a| matrix_n(&a.result_type))
}

/// The quantity dimension of a matrix-like operand (its `quantity` Scalar's
/// dimension, or `DIMENSIONLESS` for a `Real`/unknown quantity or a non-matrix).
fn matrix_quantity_dimension(t: &Type) -> DimensionVector {
    match t {
        Type::Tensor { quantity, .. } | Type::Matrix { quantity, .. } => arg_dimension(quantity),
        _ => DimensionVector::DIMENSIONLESS,
    }
}

/// The matrix quantity dimension of `args[i]` (or `DIMENSIONLESS` if absent).
fn arg_matrix_quantity(args: &[CompiledExpr], i: usize) -> DimensionVector {
    args.get(i).map_or(DimensionVector::DIMENSIONLESS, |a| {
        matrix_quantity_dimension(&a.result_type)
    })
}

/// The inner quantity type of a `Complex<Inner>` operand (clone `Inner`); for a
/// non-Complex arg, degrade to a scalar carrying the arg's dimension
/// (`Scalar<Q>`, or `Real` if dimensionless). Used by `real` / `imag` /
/// `complex_magnitude`, which all collapse a complex to its real-valued
/// quantity scalar.
fn complex_inner_or_scalar(arg: Option<&CompiledExpr>) -> Type {
    match arg.map(|a| &a.result_type) {
        Some(Type::Complex(inner)) => (**inner).clone(),
        Some(t) => scalar_or_real(arg_dimension(t)),
        None => Type::dimensionless_scalar(),
    }
}

/// The dimension of an arg's `result_type` for the math return-type algebra:
/// a `Scalar` contributes its dimension; `Real` / `Int` (and any non-Scalar)
/// contribute `DIMENSIONLESS`. Used by the dimension-CHANGING operation arms
/// (sqrt, dot, determinant, …) to extract `Q` before applying the dim algebra.
fn arg_dimension(t: &Type) -> DimensionVector {
    match t {
        Type::Scalar { dimension } => *dimension,
        _ => DimensionVector::DIMENSIONLESS,
    }
}

/// Build a dimensioned-scalar result, routing the dimensionless case back to
/// `Type::dimensionless_scalar()` (NOT `Scalar{DIMENSIONLESS}`).
///
/// This is the load-bearing Scalar-vs-Real boundary: eval yields `Value::Real`
/// for a dimensionless result and `Value::Scalar` for a dimensioned one, and
/// `value_type_kind_matches(Value::Real, Scalar{DIMENSIONLESS})` is false — so a
/// dimensionless arm MUST return `Type::dimensionless_scalar()` to keep the two-way boundary
/// agreeing (task 4182 δ).
fn scalar_or_real(dim: DimensionVector) -> Type {
    if dim.is_dimensionless() {
        Type::dimensionless_scalar()
    } else {
        Type::Scalar { dimension: dim }
    }
}

/// The quantity a literal's elements agree on: element `[0]`'s `Type` when every
/// element has the same [`arg_dimension`] (so `Int` beside `Real` agrees), else
/// `Type::dimensionless_scalar()` — also for no elements. The quantity rule
/// compares that degrade target as dimensionless: `reify_core::ty`'s module doc,
/// *What the arg side infers from a literal*.
fn homogeneous_quantity<'a>(elems: impl IntoIterator<Item = &'a Type>) -> Type {
    let mut elems = elems.into_iter();
    let Some(first) = elems.next() else {
        return Type::dimensionless_scalar();
    };
    let dim = arg_dimension(first);
    if elems.all(|e| arg_dimension(e) == dim) {
        first.clone()
    } else {
        Type::dimensionless_scalar()
    }
}

/// Recover `(n, element_quantity)` from a single list argument (`vec` / `diag`).
///
/// - `ListLiteral(elems)` → `(elems.len(), <the quantity the elements agree on>)`.
/// - otherwise → `(0, <innermost List element>)` — the DEGRADE path (D7):
///   length unknown, quantity recovered from the arg's `Type::List` where
///   possible, defaulting to `Type::dimensionless_scalar()`.
///
/// Every element is inspected, via [`homogeneous_quantity`]; `n` is the element
/// count either way.
fn list_shape(arg: &CompiledExpr) -> (usize, Type) {
    if let CompiledExprKind::ListLiteral(elems) = &arg.kind {
        (
            elems.len(),
            homogeneous_quantity(elems.iter().map(|e| &e.result_type)),
        )
    } else {
        (0, innermost_list_element(&arg.result_type))
    }
}

/// Recover `(ncols, cell_quantity)` from a depth-2 list argument (`matrix`).
///
/// - outer `ListLiteral` whose first row is itself a `ListLiteral(cells)` →
///   `(cells.len(), <the quantity every cell of every row agrees on>)`.
/// - otherwise → `(0, <innermost List element>)` — DEGRADE (D7).
///
/// ALL cells of ALL rows are inspected, via [`homogeneous_quantity`]. Scanning
/// row 0 alone would miss the heterogeneity a block-structured matrix actually
/// has — a stiffness/compliance matrix or a screw-theory spatial Jacobian is
/// uniform WITHIN a row block and differs ACROSS blocks.
///
/// Two shapes leave the literal un-inspectable and degrade the quantity as
/// well — the conservative direction D7 already takes at this function: a row
/// that is not itself a `ListLiteral`, and an EMPTY row 0. The empty row 0 pins
/// `n = 0`, which discards every later row, so inferring a quantity from those
/// rows would reject `matrix([[], [1m, 2m]])` at a `Matrix<M, N, Dimensionless>`
/// param on the strength of cells the `n` projection threw away.
///
/// `n` is unchanged: still row 0's column count, so an M×N matrix still projects
/// to `n = N` (design decision D5).
fn matrix_shape(arg: &CompiledExpr) -> (usize, Type) {
    if let CompiledExprKind::ListLiteral(rows) = &arg.kind
        && let Some(CompiledExprKind::ListLiteral(cells)) = rows.first().map(|r| &r.kind)
    {
        let ncols = cells.len();
        let row_cells: Option<Vec<&Vec<CompiledExpr>>> = rows
            .iter()
            .map(|r| match &r.kind {
                CompiledExprKind::ListLiteral(row_cells) => Some(row_cells),
                _ => None,
            })
            .collect();
        let quantity = match row_cells {
            Some(row_cells) if ncols > 0 => {
                homogeneous_quantity(row_cells.into_iter().flatten().map(|c| &c.result_type))
            }
            _ => Type::dimensionless_scalar(),
        };
        return (ncols, quantity);
    }
    (0, innermost_list_element(&arg.result_type))
}

/// Strip all leading `Type::List` wrappers, returning the innermost element
/// type (the scalar quantity). `List(List(Real))` / `List(Real)` / `Real` all
/// → `Real`. Used by the DEGRADE path so a non-literal arg still yields a
/// quantity rather than the bare `List`.
fn innermost_list_element(t: &Type) -> Type {
    let mut cur = t;
    while let Type::List(elem) = cur {
        cur = elem;
    }
    cur.clone()
}

/// Compile-time mirror of `field_reductions::compute_extremum`'s codomain→scalar
/// projection: maps the Field `codomain` type to the Value type that
/// `compute_extremum` yields at eval time.
///
/// - `Scalar` codomain → `scalar_or_real(dim)` (mirrors `wrap_codomain`)
/// - `Vector` / `Tensor` codomain → `scalar_or_real(element quantity)` (mirrors
///   `magnitude_codomain` → Euclidean/Frobenius magnitude → `wrap_codomain` on
///   the element type)
/// - other (defensive) → `Type::dimensionless_scalar()` (unreachable for well-typed fields)
fn reduce_field_codomain(codomain: &Type) -> Type {
    match codomain {
        Type::Scalar { dimension } => scalar_or_real(*dimension),
        Type::Vector { quantity, .. } | Type::Tensor { quantity, .. } => {
            scalar_or_real(arg_dimension(quantity))
        }
        // Defensive branch for any other codomain (Matrix, Point, List, nested …).
        //
        // At eval time, `magnitude_codomain` returns `None` for non-Vector/Tensor codomains
        // and `compute_extremum` falls back to `wrap_codomain` on the raw value, which
        // yields `Value::Real` for all remaining cases.  `Type::dimensionless_scalar()` is the
        // compile-time mirror of that `Value::Real` — both sides agree: unknown/unexpected
        // codomain shapes resolve to a dimensionless real.
        //
        // This branch is intentionally kept in lockstep with `magnitude_codomain`'s None
        // case in `field_reductions.rs`.  If a future change adds Frobenius reduction for
        // Matrix codomains to `magnitude_codomain`, this arm must be updated to match.
        _ => Type::dimensionless_scalar(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `math_fn_result_type(name, args)`, which must not overflow; the panic
    /// message names `name`.
    #[track_caller]
    fn result_type_of(name: &str, args: &[CompiledExpr]) -> Type {
        math_fn_result_type(name, args)
            .unwrap_or_else(|overflow| panic!("{name}: unexpected {overflow:?}"))
    }

    /// The eight construction-builtin names, frozen by the §3 contract (task
    /// 4622 adds vec3/vec2; task 5344 adds point3/point2). Local fixture so a
    /// drift in `MATH_CONSTRUCTION_NAMES` is caught against an independent list
    /// rather than against itself.
    const EXPECTED_NAMES: [&str; 8] = [
        "vec", "matrix", "diag", "identity", "vec3", "vec2", "point3", "point2",
    ];

    // ── Name-family contract (step-9 RED / step-10 GREEN) ────────────────────

    /// `is_math_typed_fn` recognises every construction-builtin name.
    #[test]
    fn is_math_typed_fn_recognises_all_construction_names() {
        for name in EXPECTED_NAMES {
            assert!(
                is_math_typed_fn(name),
                "is_math_typed_fn({name:?}) must be true (math-linalg α §3 contract)"
            );
        }
    }

    /// `is_math_typed_fn` rejects names from the other builtin families, the
    /// empty name, an unrelated name, and a sibling math name that α does NOT
    /// register (`determinant` is a β operation, not an α constructor).
    #[test]
    fn is_math_typed_fn_rejects_other_family_and_unknown_names() {
        // Geometry-query family (`units::GEOMETRY_QUERY_NAMES`).
        assert!(
            !is_math_typed_fn("volume"),
            "must reject geometry-query 'volume'"
        );
        // Dynamics-query family (`units::DYNAMICS_QUERY_NAMES`).
        assert!(
            !is_math_typed_fn("body_mass_props"),
            "must reject dynamics-query 'body_mass_props'"
        );
        // `determinant` is now an in-family OPERATION name (task 4182 δ added it
        // to MATH_OPERATION_NAMES), so it must be RECOGNISED — not rejected.
        assert!(
            is_math_typed_fn("determinant"),
            "must recognise 'determinant' — a math-linalg δ operation builtin"
        );
        // Empty / unrelated / a plausible-but-nonexistent math op.
        assert!(!is_math_typed_fn(""), "must reject empty name");
        assert!(
            !is_math_typed_fn("does_not_exist"),
            "must reject unrelated name"
        );
        assert!(
            !is_math_typed_fn("eigenvectors"),
            "must reject 'eigenvectors' — a plausible but unregistered math op"
        );
    }

    /// Case-sensitivity invariant: Reify function names are snake_case, so the
    /// PascalCase forms must not match (mirrors `is_geometry_query_is_case_sensitive`).
    #[test]
    fn is_math_typed_fn_is_case_sensitive() {
        assert!(!is_math_typed_fn("Vec"));
        assert!(!is_math_typed_fn("Matrix"));
        assert!(!is_math_typed_fn("Diag"));
        assert!(!is_math_typed_fn("Identity"));
        // task 4622 additions — PascalCase must not match.
        assert!(!is_math_typed_fn("Vec3"));
        assert!(!is_math_typed_fn("Vec2"));
        // task 5344 additions — PascalCase must not match.
        assert!(!is_math_typed_fn("Point3"));
        assert!(!is_math_typed_fn("Point2"));
    }

    /// `MATH_CONSTRUCTION_NAMES` is exactly the eight construction names (vec,
    /// matrix, diag, identity, vec3, vec2, point3, point2) — membership both
    /// ways plus an exact count (so neither a missing nor an extra name slips
    /// through). Task 4622 extended the original four-name set by adding
    /// vec3/vec2; task 5344 adds the point3/point2 twins.
    #[test]
    fn math_construction_names_are_exactly_the_eight() {
        assert_eq!(
            MATH_CONSTRUCTION_NAMES.len(),
            EXPECTED_NAMES.len(),
            "MATH_CONSTRUCTION_NAMES must hold exactly {} names, got {:?}",
            EXPECTED_NAMES.len(),
            MATH_CONSTRUCTION_NAMES
        );
        for name in EXPECTED_NAMES {
            assert!(
                MATH_CONSTRUCTION_NAMES.contains(&name),
                "MATH_CONSTRUCTION_NAMES must contain {name:?}"
            );
        }
    }

    // ── Operation name-family contract (task 4182 δ, step-1 RED / step-2 GREEN) ──

    /// The math-linalg **operation** names frozen by the task-4182 pre-1 probe:
    /// every §3 operation/function name that currently DRIFTS to the first-arg
    /// default (confirmed empirically — all are pure eval-builtins with no
    /// pub-fn signature, so they reach the `NoUserFunctions` first-arg
    /// fallback). Local fixture so a drift in `MATH_OPERATION_NAMES` is caught
    /// against an independent list rather than against itself (mirrors
    /// `EXPECTED_NAMES` for the construction family). §1.2 trig is deliberately
    /// EXCLUDED — see task-4182 / esc-4182-74. One later member, outside that
    /// probe: `vector`, direction-typing C5's `Direction -> Vector3<Dimensionless>`
    /// conversion.
    const EXPECTED_OPERATION_NAMES: [&str; 27] = [
        // scalar / element-wise
        "sqrt",
        "abs",
        "sign",
        "pow",
        "min",
        "max",
        "clamp",
        "lerp",
        // vector ops
        "dot",
        "cross",
        "normalize",
        "vector",
        "magnitude",
        "outer",
        // matrix ops
        "determinant",
        "inverse",
        "transpose",
        "trace",
        // spectral
        "eigenvalues",
        "complex_eigenvalues",
        // complex
        "complex",
        "real",
        "imag",
        "conjugate",
        "complex_magnitude",
        "phase",
        "arg",
    ];

    /// `is_math_typed_fn` recognises every math-linalg OPERATION name (the
    /// task-4182 δ scope-extension over α's construction-only family).
    #[test]
    fn is_math_typed_fn_recognises_all_operation_names() {
        for name in EXPECTED_OPERATION_NAMES {
            assert!(
                is_math_typed_fn(name),
                "is_math_typed_fn({name:?}) must be true (math-linalg δ §3 operation family)"
            );
        }
    }

    /// `MATH_OPERATION_NAMES` is exactly the pre-1 frozen operation set plus
    /// `vector` — membership both ways plus an exact count (so neither a
    /// missing nor an extra name slips through), mirroring
    /// `math_construction_names_are_exactly_the_eight`.
    #[test]
    fn math_operation_names_are_exactly_the_frozen_set() {
        assert_eq!(
            MATH_OPERATION_NAMES.len(),
            EXPECTED_OPERATION_NAMES.len(),
            "MATH_OPERATION_NAMES must hold exactly {} names, got {:?}",
            EXPECTED_OPERATION_NAMES.len(),
            MATH_OPERATION_NAMES
        );
        for name in EXPECTED_OPERATION_NAMES {
            assert!(
                MATH_OPERATION_NAMES.contains(&name),
                "MATH_OPERATION_NAMES must contain {name:?}"
            );
        }
        // Converse: no extra name beyond the frozen fixture.
        for name in MATH_OPERATION_NAMES {
            assert!(
                EXPECTED_OPERATION_NAMES.contains(name),
                "MATH_OPERATION_NAMES has unexpected entry {name:?} not in the frozen set"
            );
        }
    }

    /// Both families are recognised by `is_math_typed_fn`, but they remain
    /// distinct slices — δ ORs them rather than merging (so α's
    /// `math_construction_names_are_exactly_the_eight` stays valid).
    #[test]
    fn is_math_typed_fn_recognises_construction_and_operation_alike() {
        for name in EXPECTED_NAMES {
            assert!(
                is_math_typed_fn(name),
                "construction name {name:?} must still resolve"
            );
        }
        for name in EXPECTED_OPERATION_NAMES {
            assert!(
                is_math_typed_fn(name),
                "operation name {name:?} must resolve"
            );
        }
    }

    /// Case-sensitivity invariant for the operation family: Reify function
    /// names are snake_case, so PascalCase forms must not match (mirrors
    /// `is_math_typed_fn_is_case_sensitive` for the construction family).
    #[test]
    fn is_math_typed_fn_operation_names_are_case_sensitive() {
        assert!(!is_math_typed_fn("Sqrt"));
        assert!(!is_math_typed_fn("Determinant"));
        assert!(!is_math_typed_fn("Eigenvalues"));
        assert!(!is_math_typed_fn("Complex"));
    }

    // ── Transcendental name-family contract (task 4352) ──────────────────────

    /// The §1.2 trig/transcendental builtin names frozen by the task-4352 probe.
    /// Mirrors `EXPECTED_OPERATION_NAMES` for convention parity. Note: asserting
    /// `MATH_TRANSCENDENTAL_NAMES == EXPECTED_TRANSCENDENTAL_NAMES` catches
    /// accidental additions/deletions; substantive protection against a wrong
    /// name in the slice comes from the recognition and disjointness tests.
    const EXPECTED_TRANSCENDENTAL_NAMES: [&str; 9] = [
        "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "exp", "log",
    ];

    /// `is_math_typed_fn` recognises every §1.2 trig/transcendental name.
    #[test]
    fn is_math_typed_fn_recognises_all_transcendental_names() {
        for name in EXPECTED_TRANSCENDENTAL_NAMES {
            assert!(
                is_math_typed_fn(name),
                "is_math_typed_fn({name:?}) must be true (§1.2 trig/transcendental family, task 4352)"
            );
        }
    }

    /// Case-sensitivity invariant for the trig/transcendental family.
    #[test]
    fn is_math_typed_fn_transcendental_names_are_case_sensitive() {
        assert!(!is_math_typed_fn("Sin"));
        assert!(!is_math_typed_fn("Cos"));
        assert!(!is_math_typed_fn("Exp"));
        assert!(!is_math_typed_fn("Log"));
        assert!(!is_math_typed_fn("Atan2"));
    }

    /// `MATH_TRANSCENDENTAL_NAMES` is exactly the 9 frozen §1.2 names —
    /// membership both ways plus an exact count (convention parity with
    /// `math_operation_names_are_exactly_the_frozen_set`; substantive
    /// protection comes from the recognition and disjointness tests).
    #[test]
    fn math_transcendental_names_are_exactly_the_frozen_set() {
        assert_eq!(
            MATH_TRANSCENDENTAL_NAMES.len(),
            EXPECTED_TRANSCENDENTAL_NAMES.len(),
            "MATH_TRANSCENDENTAL_NAMES must hold exactly {} names, got {:?}",
            EXPECTED_TRANSCENDENTAL_NAMES.len(),
            MATH_TRANSCENDENTAL_NAMES
        );
        for name in EXPECTED_TRANSCENDENTAL_NAMES {
            assert!(
                MATH_TRANSCENDENTAL_NAMES.contains(&name),
                "MATH_TRANSCENDENTAL_NAMES must contain {name:?}"
            );
        }
        for name in MATH_TRANSCENDENTAL_NAMES {
            assert!(
                EXPECTED_TRANSCENDENTAL_NAMES.contains(name),
                "MATH_TRANSCENDENTAL_NAMES has unexpected entry {name:?} not in the frozen set"
            );
        }
    }

    /// All three families are recognised by `is_math_typed_fn` — construction,
    /// operation, and trig/transcendental — as distinct sibling slices.
    #[test]
    fn is_math_typed_fn_recognises_construction_operation_and_transcendental_alike() {
        for name in EXPECTED_NAMES {
            assert!(
                is_math_typed_fn(name),
                "construction name {name:?} must resolve"
            );
        }
        for name in EXPECTED_OPERATION_NAMES {
            assert!(
                is_math_typed_fn(name),
                "operation name {name:?} must resolve"
            );
        }
        for name in EXPECTED_TRANSCENDENTAL_NAMES {
            assert!(
                is_math_typed_fn(name),
                "transcendental name {name:?} must resolve (task 4352)"
            );
        }
    }

    // ── Result-type resolution (step-11 RED / step-12 GREEN) ─────────────────

    use reify_core::DimensionVector;
    use reify_core::identity::ValueCellId;
    use reify_ir::Value;

    /// A dimensionless `Real` element expression (`result_type = Type::dimensionless_scalar()`).
    fn real_elem(v: f64) -> CompiledExpr {
        CompiledExpr::literal(Value::Real(v), Type::dimensionless_scalar())
    }

    /// A `Scalar<dimension>` element expression at an arbitrary dimension.
    fn scalar_elem(v: f64, dimension: DimensionVector) -> CompiledExpr {
        CompiledExpr::literal(
            Value::Scalar {
                si_value: v,
                dimension,
            },
            Type::Scalar { dimension },
        )
    }

    /// A `Scalar<Length>` element expression.
    fn length_elem(v: f64) -> CompiledExpr {
        scalar_elem(v, DimensionVector::LENGTH)
    }

    /// A `Scalar<Mass>` element expression — a SECOND concrete dimension, so a
    /// literal can disagree with [`length_elem`] on dimension without either
    /// side being dimensionless.
    fn mass_elem(v: f64) -> CompiledExpr {
        scalar_elem(v, DimensionVector::MASS)
    }

    /// A `ListLiteral` of `elems` whose own `result_type` is `List(elem_ty)`.
    /// `math_fn_result_type` reads N + quantity from the ELEMENT structure, not
    /// from this outer result_type, so its exact value is immaterial — set
    /// realistically anyway.
    fn list_lit(elems: Vec<CompiledExpr>, elem_ty: Type) -> CompiledExpr {
        CompiledExpr::list_literal(elems, Type::List(Box::new(elem_ty)))
    }

    /// A depth-2 `matrix` `ListLiteral` laid out row-major — the module's single
    /// matrix-literal builder. Each row's own `result_type` is immaterial for
    /// the same reason [`list_lit`]'s is, so it stays dimensionless throughout;
    /// only the CELL expressions carry the types under test. A row that is
    /// deliberately NOT a well-formed cell list (the un-inspectable-row case)
    /// cannot be expressed here and is built inline at its one call site.
    fn matrix_lit(rows: Vec<Vec<CompiledExpr>>) -> CompiledExpr {
        let rows = rows
            .into_iter()
            .map(|cells| list_lit(cells, Type::dimensionless_scalar()))
            .collect();
        list_lit(rows, Type::List(Box::new(Type::dimensionless_scalar())))
    }

    /// (a) `vec` over a 3-element dimensionless `ListLiteral` →
    /// `Vector{n:3, quantity:Real}`.
    #[test]
    fn vec_result_type_dimensionless_is_vector_n3_real() {
        let arg = list_lit(
            vec![real_elem(1.0), real_elem(2.0), real_elem(3.0)],
            Type::dimensionless_scalar(),
        );
        assert_eq!(
            result_type_of("vec", &[arg]),
            Type::Vector {
                n: 3,
                quantity: Box::new(Type::dimensionless_scalar())
            }
        );
    }

    /// (b) `vec` over `Scalar<Length>` elements → `Vector{n:2, quantity:Scalar<Length>}`.
    #[test]
    fn vec_result_type_length_preserves_quantity() {
        let len_ty = Type::Scalar {
            dimension: DimensionVector::LENGTH,
        };
        let arg = list_lit(vec![length_elem(1.0), length_elem(2.0)], len_ty.clone());
        assert_eq!(
            result_type_of("vec", &[arg]),
            Type::Vector {
                n: 2,
                quantity: Box::new(len_ty)
            }
        );
    }

    // ── Heterogeneous literals degrade the quantity slot (task 5889) ─────────
    //
    // The homogeneous half: `vec_result_type_length_preserves_quantity` above.

    /// A `vec` literal mixing a dimensioned element with dimensionless ones
    /// infers NO dimension: the quantity degrades to `Type::dimensionless_scalar()`
    /// while `n` still counts every element.
    #[test]
    fn vec_result_type_heterogeneous_elements_degrade_quantity_to_dimensionless() {
        let arg = list_lit(
            vec![length_elem(1.0), real_elem(0.0), real_elem(0.0)],
            Type::dimensionless_scalar(),
        );
        assert_eq!(
            result_type_of("vec", &[arg]),
            Type::Vector {
                n: 3,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "vec([1m, 0, 0]) must infer no dimension — its elements disagree — while \
             keeping n = 3"
        );
    }

    /// Two DIFFERENT concrete dimensions degrade too, not just dimensioned
    /// mixed with bare: the rule is "the elements agree", not "no element is
    /// dimensionless".
    #[test]
    fn vec_result_type_cross_dimension_elements_degrade_quantity_to_dimensionless() {
        let arg = list_lit(
            vec![length_elem(1.0), mass_elem(2.0)],
            Type::dimensionless_scalar(),
        );
        assert_eq!(
            result_type_of("vec", &[arg]),
            Type::Vector {
                n: 2,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "vec([1m, 2kg]) must infer no dimension — Length and Mass disagree"
        );
    }

    /// `diag` is `list_shape`'s SECOND consumer, so the degrade is pinned at
    /// both call sites and not just at `vec`.
    #[test]
    fn diag_result_type_heterogeneous_elements_degrade_quantity_to_dimensionless() {
        let arg = list_lit(
            vec![length_elem(1.0), real_elem(0.0), real_elem(0.0)],
            Type::dimensionless_scalar(),
        );
        assert_eq!(
            result_type_of("diag", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 3,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "diag([1m, 0, 0]) must degrade its quantity exactly as `vec` does — both \
             route through `list_shape`"
        );
    }

    /// FENCE — `Int` and `Real` elements AGREE (both dimensionless), so nothing
    /// degrades and element `[0]`'s `Type::Int` survives verbatim: agreement is
    /// by dimension, not `Type`.
    #[test]
    fn vec_result_type_int_and_real_elements_agree_and_keep_int_quantity() {
        let arg = list_lit(
            vec![
                CompiledExpr::literal(Value::Int(1), Type::Int),
                real_elem(2.0),
            ],
            Type::dimensionless_scalar(),
        );
        assert_eq!(
            result_type_of("vec", &[arg]),
            Type::Vector {
                n: 2,
                quantity: Box::new(Type::Int)
            },
            "Int and Real are both DIMENSIONLESS, so they agree and element [0]'s \
             Type::Int must survive — the heterogeneity check compares dimensions, \
             not Types"
        );
    }

    /// FENCE, MIRRORED — the same dimensionless pair in the other ORDER keeps
    /// element `[0]`'s `Type` too, and so yields `Real` rather than `Int`.
    #[test]
    fn vec_result_type_real_and_int_elements_agree_and_keep_real_quantity() {
        let arg = list_lit(
            vec![
                real_elem(2.0),
                CompiledExpr::literal(Value::Int(1), Type::Int),
            ],
            Type::dimensionless_scalar(),
        );
        assert_eq!(
            result_type_of("vec", &[arg]),
            Type::Vector {
                n: 2,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "vec([2.0, 1]) must keep element [0]'s Real, mirroring vec([1, 2.0]) \
             keeping Int — the retained Type follows the order, the inferred \
             dimension does not"
        );
    }

    // ── vec3/vec2 result-type tests (task 4622 S1 RED) ───────────────────────

    /// (c-4622a) `vec3` over 3 dimensionless Real args →
    /// `Vector{n:3, quantity:Real}` (n fixed from name, quantity from the
    /// dimension the components agree on).
    ///
    /// RED until S2 adds the `"vec3"` arm to `math_fn_result_type`.
    #[test]
    fn vec3_result_type_dimensionless_is_vector_n3_real() {
        let args = vec![real_elem(0.0), real_elem(0.0), real_elem(1.0)];
        assert_eq!(
            result_type_of("vec3", &args),
            Type::Vector {
                n: 3,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "vec3(0,0,1) must type as Vector{{n:3, quantity:Real}}"
        );
    }

    /// (c-4622b) `vec2` over 2 `Scalar<Length>` args →
    /// `Vector{n:2, quantity:Scalar<Length>}` (quantity from the dimension the
    /// components agree on).
    ///
    /// RED until S2 adds the `"vec2"` arm to `math_fn_result_type`.
    #[test]
    fn vec2_result_type_length_is_vector_n2_length() {
        let len_ty = Type::Scalar {
            dimension: DimensionVector::LENGTH,
        };
        let args = vec![length_elem(1.0), length_elem(2.0)];
        assert_eq!(
            result_type_of("vec2", &args),
            Type::Vector {
                n: 2,
                quantity: Box::new(len_ty)
            },
            "vec2(1m, 2m) must type as Vector{{n:2, quantity:Scalar<Length>}}"
        );
    }

    // ── Heterogeneous components degrade the quantity slot (task 5889) ───────
    //
    // The homogeneous half: `vec2_result_type_length_is_vector_n2_length` above,
    // `point3_result_type_length_is_point_n3_length` below.

    /// `vec3` whose components DISAGREE on dimension infers no dimension. `n`
    /// still comes from the NAME suffix, never from the arguments — asserting
    /// the whole `Type` pins both at once.
    #[test]
    fn vec3_result_type_heterogeneous_components_degrade_quantity_to_dimensionless() {
        let args = vec![length_elem(1.0), real_elem(0.0), real_elem(0.0)];
        assert_eq!(
            result_type_of("vec3", &args),
            Type::Vector {
                n: 3,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "vec3(1m, 0, 0) must infer no dimension — its components disagree — while \
             n stays 3, fixed from the name"
        );
    }

    /// The `point` twin, which shares this one collapsed arm: the degrade must
    /// not be `Vector`-only.
    #[test]
    fn point3_result_type_heterogeneous_components_degrade_quantity_to_dimensionless() {
        let args = vec![length_elem(1.0), real_elem(0.0), real_elem(0.0)];
        assert_eq!(
            result_type_of("point3", &args),
            Type::Point {
                n: 3,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "point3(1m, 0, 0) must degrade exactly as its vec3 twin does — one arm \
             serves both"
        );
    }

    /// Two DIFFERENT concrete dimensions degrade too, and `vec2` is covered:
    /// the rule is "the components agree", not "no component is dimensionless".
    #[test]
    fn vec2_result_type_cross_dimension_components_degrade_quantity_to_dimensionless() {
        let args = vec![length_elem(1.0), mass_elem(2.0)];
        assert_eq!(
            result_type_of("vec2", &args),
            Type::Vector {
                n: 2,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "vec2(1m, 2kg) must infer no dimension — Length and Mass disagree"
        );
    }

    // ── point3/point2 result-type tests (task 5344, esc-5344-4 grant) ─────────

    /// `point3` over 3 `Scalar<Length>` args → `Point{n:3, quantity:Scalar<Length>}`,
    /// exactly symmetric with the `vec3` arm above (same eval helper
    /// `construct_point_or_vector(args, 3, ·)`, one bool apart).
    ///
    /// This also makes the VALUE constructor agree with the same-named TYPE
    /// constructor: `Type::point3(q)` is an established `reify_core` helper
    /// meaning exactly `Type::Point { n: 3, quantity: q }`, so typing the call
    /// `point3(0mm, 0mm, 0mm)` as `Point3<Length>` invents no new convention.
    ///
    /// RED until the `"point3"` arm is added to `math_fn_result_type`.
    #[test]
    fn point3_result_type_length_is_point_n3_length() {
        let len_ty = Type::Scalar {
            dimension: DimensionVector::LENGTH,
        };
        let args = vec![length_elem(0.0), length_elem(0.0), length_elem(0.0)];
        assert_eq!(
            result_type_of("point3", &args),
            Type::Point {
                n: 3,
                quantity: Box::new(len_ty)
            },
            "point3(0mm, 0mm, 0mm) must type as Point{{n:3, quantity:Scalar<Length>}}"
        );
    }

    /// `point2` over 2 `Scalar<Length>` args → `Point{n:2, quantity:Scalar<Length>}`
    /// — same pattern as `point3`, mirroring the `vec2`/`vec3` pair.
    ///
    /// RED until the `"point2"` arm is added to `math_fn_result_type`.
    #[test]
    fn point2_result_type_length_is_point_n2_length() {
        let len_ty = Type::Scalar {
            dimension: DimensionVector::LENGTH,
        };
        let args = vec![length_elem(1.0), length_elem(2.0)];
        assert_eq!(
            result_type_of("point2", &args),
            Type::Point {
                n: 2,
                quantity: Box::new(len_ty)
            },
            "point2(1m, 2m) must type as Point{{n:2, quantity:Scalar<Length>}}"
        );
    }

    /// `point3` over dimensionless args → `Point{n:3, quantity:Real}`: `n` is
    /// fixed from the NAME, the quantity slot tracks the dimension the arguments
    /// agree on. Pins that the quantity is argument-DERIVED (not hard-coded to
    /// Length), which is the whole reason this family needs the args-aware
    /// resolver shape.
    ///
    /// RED until the `"point3"` arm is added to `math_fn_result_type`.
    #[test]
    fn point3_result_type_dimensionless_is_point_n3_real() {
        let args = vec![real_elem(0.0), real_elem(0.0), real_elem(1.0)];
        assert_eq!(
            result_type_of("point3", &args),
            Type::Point {
                n: 3,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "point3(0, 0, 1) must type as Point{{n:3, quantity:Real}} — the quantity \
             slot is derived from the dimension the arguments agree on, not fixed to \
             Length"
        );
    }

    /// The point twins must NOT type as their `vec` counterparts, and must NOT
    /// fall through to the first argument's `Scalar` type.
    ///
    /// The Scalar negative is the one that was load-bearing for task 5344: with
    /// `point3(..)` typed `Scalar[m]`, `t * origin` in `examples/m10_geometric_types.ri`
    /// hit `E_ArithOperandKind` ("operator `*` is undefined for operand kinds
    /// `Transform3` and `Scalar[m]`") once step-8 made `transform3(..)` produce a
    /// real `Type::Transform(3)`. `type_compat.rs`'s `(Transform(n), Point{n})`
    /// Mul rule — which sits alongside its Vector and Transform twins — then
    /// makes the expression well-typed again.
    ///
    /// RED until the point arms are added to `math_fn_result_type`.
    #[test]
    fn point_constructors_are_neither_vector_nor_scalar() {
        let args3 = vec![length_elem(0.0), length_elem(0.0), length_elem(0.0)];
        let args2 = vec![length_elem(0.0), length_elem(0.0)];
        for (name, args) in [("point3", &args3), ("point2", &args2)] {
            let ty = result_type_of(name, args);
            assert!(
                matches!(ty, Type::Point { .. }),
                "{name}(..) must resolve to a Type::Point, got {ty:?}"
            );
            assert!(
                !matches!(ty, Type::Vector { .. }),
                "{name}(..) must NOT type as a Vector — the point/vec twins differ \
                 only by `construct_point_or_vector`'s bool, and conflating them \
                 would break the Point-vs-Vector arms in type_compat.rs, got {ty:?}"
            );
            assert!(
                !matches!(ty, Type::Scalar { .. }),
                "{name}(..) must NOT adopt the first argument's Scalar type (the \
                 old first-arg fallback), got {ty:?}"
            );
        }
    }

    /// (c) `matrix` over a depth-2 2×2 `ListLiteral` → `Tensor{rank:2, n:2, quantity:Real}`.
    #[test]
    fn matrix_result_type_2x2_is_tensor_rank2_n2_real() {
        let arg = matrix_lit(vec![
            vec![real_elem(1.0), real_elem(2.0)],
            vec![real_elem(3.0), real_elem(4.0)],
        ]);
        assert_eq!(
            result_type_of("matrix", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 2,
                quantity: Box::new(Type::dimensionless_scalar())
            }
        );
    }

    // ── Heterogeneous matrix literals degrade the quantity slot (task 5889) ──

    /// Heterogeneity WITHIN row 0 degrades the quantity, while `n` stays row
    /// 0's COLUMN count (D5 is untouched by this narrowing).
    #[test]
    fn matrix_result_type_heterogeneous_first_row_degrades_quantity_to_dimensionless() {
        let arg = matrix_lit(vec![
            vec![length_elem(1.0), real_elem(0.0), real_elem(0.0)],
            vec![real_elem(0.0), real_elem(0.0), real_elem(0.0)],
            vec![real_elem(0.0), real_elem(0.0), real_elem(0.0)],
        ]);
        assert_eq!(
            result_type_of("matrix", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 3,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "a matrix whose cells disagree must infer no dimension, while n stays the \
             row-0 column count (3)"
        );
    }

    /// Every row is internally homogeneous and the rows disagree with EACH
    /// OTHER — the block-structured stiffness shape (`N/m` rows beside `N·m/rad²`
    /// rows). A row-0-only check would pass this literal through.
    #[test]
    fn matrix_result_type_heterogeneous_across_rows_degrades_quantity_to_dimensionless() {
        let arg = matrix_lit(vec![
            vec![
                scalar_elem(1.0, DimensionVector::STIFFNESS),
                scalar_elem(2.0, DimensionVector::STIFFNESS),
            ],
            vec![
                scalar_elem(1.0, DimensionVector::ROTATIONAL_STIFFNESS),
                scalar_elem(2.0, DimensionVector::ROTATIONAL_STIFFNESS),
            ],
        ]);
        assert_eq!(
            result_type_of("matrix", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 2,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "rows that are each internally homogeneous but disagree ACROSS rows must \
             still degrade — row 0 alone is not evidence about the matrix"
        );
    }

    /// A later row that is not itself a `ListLiteral` is not inspectable, so the
    /// literal is not fully known and the quantity degrades — the conservative
    /// direction D7 already established at this function. `n` is still row 0's
    /// column count.
    #[test]
    fn matrix_result_type_uninspectable_later_row_degrades_quantity_to_dimensionless() {
        let row0 = list_lit(
            vec![length_elem(1.0), length_elem(0.0)],
            Type::Scalar {
                dimension: DimensionVector::LENGTH,
            },
        );
        let row1 = CompiledExpr::value_ref(
            ValueCellId::new("S", "r"),
            Type::List(Box::new(Type::Scalar {
                dimension: DimensionVector::LENGTH,
            })),
        );
        let arg = list_lit(
            vec![row0, row1],
            Type::List(Box::new(Type::Scalar {
                dimension: DimensionVector::LENGTH,
            })),
        );
        assert_eq!(
            result_type_of("matrix", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 2,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "a row that cannot be inspected leaves the literal unknown, so the quantity \
             degrades rather than being inferred from the rows that happen to be visible"
        );
    }

    /// An EMPTY row 0 pins `n = 0`, which discards every later row — so the
    /// quantity must not be read out of those rows either.
    #[test]
    fn matrix_result_type_empty_first_row_degrades_quantity_to_dimensionless() {
        let arg = matrix_lit(vec![vec![], vec![length_elem(1.0), length_elem(2.0)]]);
        assert_eq!(
            result_type_of("matrix", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 0,
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "an empty row 0 leaves the shape unrecoverable, so neither n nor the \
             quantity may be taken from the rows that follow it"
        );
    }

    /// FENCE — a fully homogeneous dimensioned matrix KEEPS its precise
    /// quantity. The change narrows when the inference applies; it is not a
    /// blanket degrade of every dimensioned `matrix(…)`.
    #[test]
    fn matrix_result_type_homogeneous_dimensioned_keeps_quantity() {
        let len_ty = Type::Scalar {
            dimension: DimensionVector::LENGTH,
        };
        let arg = matrix_lit(vec![
            vec![length_elem(1.0), length_elem(0.0)],
            vec![length_elem(0.0), length_elem(1.0)],
        ]);
        assert_eq!(
            result_type_of("matrix", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 2,
                quantity: Box::new(len_ty)
            },
            "every cell is Length, so the cells AGREE and the precise quantity survives"
        );
    }

    /// (d) `diag` over a 3-element `ListLiteral` → `Tensor{rank:2, n:3, quantity:Real}`.
    #[test]
    fn diag_result_type_is_tensor_rank2_n3_real() {
        let arg = list_lit(
            vec![real_elem(3.0), real_elem(5.0), real_elem(7.0)],
            Type::dimensionless_scalar(),
        );
        assert_eq!(
            result_type_of("diag", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 3,
                quantity: Box::new(Type::dimensionless_scalar())
            }
        );
    }

    /// (e) `identity` over `Literal(Value::Int(4))` → `Tensor{rank:2, n:4, quantity:Real}`
    /// (dimensionless).
    #[test]
    fn identity_result_type_is_tensor_rank2_n4_real() {
        let arg = CompiledExpr::literal(Value::Int(4), Type::Int);
        assert_eq!(
            result_type_of("identity", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 4,
                quantity: Box::new(Type::dimensionless_scalar())
            }
        );
    }

    /// (f) DEGRADE (locks D7): a non-literal `vec` arg — a `ValueRef` typed
    /// `List(Real)` whose length is NOT statically known — must STILL resolve to
    /// a `Type::Vector{..}` variant (quantity recovered from the `List` element),
    /// NEVER the first-arg `Type::List`. Falling through to `List` would make the
    /// eval'd `Value::Vector` fail `value_type_kind_matches` at runtime.
    #[test]
    fn vec_result_type_non_literal_arg_degrades_to_vector_not_list() {
        let arg = CompiledExpr::value_ref(
            ValueCellId::new("S", "x"),
            Type::List(Box::new(Type::dimensionless_scalar())),
        );
        let result = result_type_of("vec", &[arg]);
        assert!(
            !matches!(result, Type::List(_)),
            "non-literal vec arg must NOT degrade to Type::List (D7), got {result:?}"
        );
        match result {
            Type::Vector { quantity, .. } => assert_eq!(
                *quantity,
                Type::dimensionless_scalar(),
                "degraded Vector quantity should be recovered from the List element"
            ),
            other => panic!("expected a Type::Vector variant, got {other:?}"),
        }
    }

    // ── D7 degrade-path coverage (amendment: reviewer test_coverage) ─────────
    // The DEGRADE invariant (D7) — a non-statically-determinable arg must still
    // resolve to the correct Vector/Tensor *variant*, never the first-arg
    // List/Int — was originally unit-tested only for `vec` (test f). These pin
    // the same invariant for the matrix/diag/identity branches that protect it.

    /// `matrix`, degrade branch 1: a non-literal arg (a `ValueRef` typed
    /// `List(List(Real))`, length unknown) must STILL resolve to a rank-2
    /// `Type::Tensor` variant, NEVER the first-arg `Type::List`. A `List`
    /// fallback would make the eval'd `Value::Tensor` fail
    /// `value_type_kind_matches` at runtime.
    #[test]
    fn matrix_result_type_non_literal_arg_degrades_to_tensor_not_list() {
        let arg = CompiledExpr::value_ref(
            ValueCellId::new("S", "m"),
            Type::List(Box::new(Type::List(Box::new(Type::dimensionless_scalar())))),
        );
        let result = result_type_of("matrix", &[arg]);
        assert!(
            !matches!(result, Type::List(_)),
            "non-literal matrix arg must NOT degrade to Type::List (D7), got {result:?}"
        );
        assert!(
            matches!(result, Type::Tensor { rank: 2, .. }),
            "non-literal matrix arg must degrade to a rank-2 Type::Tensor variant, got {result:?}"
        );
    }

    /// `matrix`, degrade branch 2: an outer `ListLiteral` whose first row is NOT
    /// itself a `ListLiteral` (a malformed depth-1 list, e.g. `matrix([1.0, 2.0])`)
    /// must STILL resolve to a rank-2 `Type::Tensor` variant, never `Type::List`.
    #[test]
    fn matrix_result_type_non_list_first_row_degrades_to_tensor_not_list() {
        let arg = list_lit(
            vec![real_elem(1.0), real_elem(2.0)],
            Type::dimensionless_scalar(),
        );
        let result = result_type_of("matrix", &[arg]);
        assert!(
            !matches!(result, Type::List(_)),
            "matrix with a non-list first row must NOT degrade to Type::List (D7), got {result:?}"
        );
        assert!(
            matches!(result, Type::Tensor { rank: 2, .. }),
            "matrix with a non-list first row must degrade to a rank-2 Type::Tensor variant, got {result:?}"
        );
    }

    /// `diag`: a non-literal arg (a `ValueRef` typed `List(Real)`) must STILL
    /// resolve to a rank-2 `Type::Tensor` variant, never the first-arg `Type::List`.
    #[test]
    fn diag_result_type_non_literal_arg_degrades_to_tensor_not_list() {
        let arg = CompiledExpr::value_ref(
            ValueCellId::new("S", "d"),
            Type::List(Box::new(Type::dimensionless_scalar())),
        );
        let result = result_type_of("diag", &[arg]);
        assert!(
            !matches!(result, Type::List(_)),
            "non-literal diag arg must NOT degrade to Type::List (D7), got {result:?}"
        );
        assert!(
            matches!(result, Type::Tensor { rank: 2, .. }),
            "non-literal diag arg must degrade to a rank-2 Type::Tensor variant, got {result:?}"
        );
    }

    /// `identity`: a non-literal / non-Int / non-positive arg must STILL resolve
    /// to a rank-2 `Type::Tensor` variant, NEVER the first-arg `Type::Int`.
    /// (`identity` always types as a Tensor; only `n` is unknown off the literal
    /// path.)
    #[test]
    fn identity_result_type_non_literal_arg_degrades_to_tensor_not_int() {
        let cases = [
            (
                "non-literal ValueRef<Int>",
                CompiledExpr::value_ref(ValueCellId::new("S", "i"), Type::Int),
            ),
            (
                "non-positive Literal(Int(0))",
                CompiledExpr::literal(Value::Int(0), Type::Int),
            ),
            (
                "non-Int Literal(Real)",
                CompiledExpr::literal(Value::Real(4.0), Type::dimensionless_scalar()),
            ),
        ];
        for (label, arg) in cases {
            let result = result_type_of("identity", &[arg]);
            assert!(
                !matches!(result, Type::Int),
                "identity degrade ({label}) must NOT yield Type::Int (D7), got {result:?}"
            );
            assert!(
                matches!(result, Type::Tensor { rank: 2, .. }),
                "identity degrade ({label}) must yield a rank-2 Type::Tensor variant, got {result:?}"
            );
        }
    }

    // ── Non-square projection (amendment: reviewer design_coherence) ─────────

    /// NON-SQUARE `matrix` projects to `n = column count` (locks D5). A 2×3
    /// matrix (`matrix([[1,2,3],[4,5,6]])`) types as `Tensor{rank:2, n:3}` — the
    /// row count (M=2) is intentionally discarded. Pins the documented
    /// projection so a future `Type::Tensor.n` consumer can't silently assume a
    /// square N×N. Prior matrix tests only covered the square 2×2 case.
    #[test]
    fn matrix_result_type_non_square_projects_to_column_count() {
        // 2 rows, 3 columns.
        let arg = matrix_lit(vec![
            vec![real_elem(1.0), real_elem(2.0), real_elem(3.0)],
            vec![real_elem(4.0), real_elem(5.0), real_elem(6.0)],
        ]);
        assert_eq!(
            result_type_of("matrix", &[arg]),
            Type::Tensor {
                rank: 2,
                n: 3, // column count (3), NOT row count (2) — D5
                quantity: Box::new(Type::dimensionless_scalar())
            },
            "non-square 2x3 matrix must project to n = column count = 3 (D5)"
        );
    }

    // ── Operation result-type: scalar / element fns ──────────────────────────
    // (task 4182 δ, step-3 RED / step-4 GREEN)

    /// A value-agnostic typed arg — `math_fn_result_type` reads only
    /// `result_type`, so the carried `Value` is immaterial (use `Undef`).
    fn typed(ty: Type) -> CompiledExpr {
        CompiledExpr::literal(Value::Undef, ty)
    }

    /// `Type::Scalar { dimension }` shorthand for tests.
    fn sca(dim: DimensionVector) -> Type {
        Type::Scalar { dimension: dim }
    }

    /// sqrt halves the dimension exponents: sqrt(Scalar<Length²>) → Scalar<Length>
    /// (`LENGTH.pow(2).root(2)`).
    #[test]
    fn sqrt_of_area_is_length() {
        let area = sca(DimensionVector::LENGTH.pow(2)); // == AREA
        assert_eq!(
            result_type_of("sqrt", &[typed(area)]),
            sca(DimensionVector::LENGTH)
        );
    }

    /// sqrt of a dimensionless arg stays `Type::dimensionless_scalar()` (NOT Scalar{DIMENSIONLESS})
    /// so the cell type matches the eval `Value::Real` under `value_type_kind_matches`.
    #[test]
    fn sqrt_of_real_is_real() {
        assert_eq!(
            result_type_of("sqrt", &[real_elem(4.0)]),
            Type::dimensionless_scalar()
        );
    }

    /// abs preserves a Scalar's dimension verbatim.
    #[test]
    fn abs_of_scalar_preserves_dimension() {
        assert_eq!(
            result_type_of("abs", &[length_elem(1.0)]),
            sca(DimensionVector::LENGTH)
        );
    }

    /// abs of a `Complex<Inner>` strips the Complex, returning the inner Scalar.
    #[test]
    fn abs_of_complex_strips_to_inner_scalar() {
        let z = typed(Type::Complex(Box::new(sca(DimensionVector::LENGTH))));
        assert_eq!(result_type_of("abs", &[z]), sca(DimensionVector::LENGTH));
    }

    /// sign is dimensionless regardless of arg → `Type::dimensionless_scalar()`.
    #[test]
    fn sign_is_real() {
        assert_eq!(
            result_type_of("sign", &[length_elem(1.0)]),
            Type::dimensionless_scalar()
        );
    }

    /// pow is pinned to `Type::dimensionless_scalar()` (PRD §3 footnote — prevents the
    /// dimensioned-arg misread).
    #[test]
    fn pow_is_real() {
        assert_eq!(
            result_type_of("pow", &[length_elem(1.0), real_elem(2.0)]),
            Type::dimensionless_scalar()
        );
    }

    /// min/max are identity over the first arg's type, PRESERVING its kind:
    /// min(Scalar<Q>,…) → Scalar<Q>, but max(Real,Real) → Real (not
    /// Scalar{DIMENSIONLESS} — the D6/D7 kind-drift hazard).
    #[test]
    fn min_max_are_kind_preserving_identity() {
        assert_eq!(
            result_type_of("min", &[length_elem(1.0), length_elem(2.0)]),
            sca(DimensionVector::LENGTH)
        );
        assert_eq!(
            result_type_of("max", &[length_elem(1.0), length_elem(2.0)]),
            sca(DimensionVector::LENGTH)
        );
        assert_eq!(
            result_type_of("max", &[real_elem(1.0), real_elem(2.0)]),
            Type::dimensionless_scalar(),
            "max(Real,Real) must stay Real (kind-preserving identity), not Scalar"
        );
    }

    /// clamp/lerp are identity over the first arg's type (kind-preserving).
    #[test]
    fn clamp_lerp_are_identity() {
        assert_eq!(
            result_type_of(
                "clamp",
                &[length_elem(1.0), length_elem(0.0), length_elem(2.0)]
            ),
            sca(DimensionVector::LENGTH)
        );
        assert_eq!(
            result_type_of(
                "lerp",
                &[length_elem(0.0), length_elem(2.0), real_elem(0.5)]
            ),
            sca(DimensionVector::LENGTH)
        );
    }

    // ── Operation result-type: vector ops ────────────────────────────────────
    // (task 4182 δ, step-5 RED / step-6 GREEN)

    /// `Type::Vector { n, quantity: Scalar<dim> }` shorthand for tests.
    fn vecq(n: usize, dim: DimensionVector) -> Type {
        Type::Vector {
            n,
            quantity: Box::new(sca(dim)),
        }
    }

    /// dot multiplies the operand dimensions: dot(Vec<2,L>, Vec<2,L>) → Scalar<Area>.
    #[test]
    fn dot_of_length_vectors_is_area() {
        let v = typed(vecq(2, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("dot", &[v.clone(), v]),
            sca(DimensionVector::LENGTH.mul(&DimensionVector::LENGTH))
        );
    }

    /// cross multiplies dims and stays a 3-vector: cross(Vec<3,L>, Vec<3,F>) →
    /// Vector<3, Scalar<L·F>>.
    #[test]
    fn cross_of_length_force_is_vector3_torque() {
        let a = typed(vecq(3, DimensionVector::LENGTH));
        let b = typed(vecq(3, DimensionVector::FORCE));
        assert_eq!(
            result_type_of("cross", &[a, b]),
            Type::Vector {
                n: 3,
                quantity: Box::new(sca(DimensionVector::LENGTH.mul(&DimensionVector::FORCE)))
            }
        );
    }

    /// normalize is dimensionless and preserves N: normalize(Vec<4,L>) → Vector<4, Real>.
    #[test]
    fn normalize_is_dimensionless_vector_preserving_n() {
        let v = typed(vecq(4, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("normalize", &[v]),
            Type::Vector {
                n: 4,
                quantity: Box::new(Type::dimensionless_scalar())
            }
        );
    }

    /// magnitude collapses a vector to its quantity scalar: magnitude(Vec<3,L>) → Scalar<L>.
    #[test]
    fn magnitude_is_quantity_scalar() {
        let v = typed(vecq(3, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("magnitude", &[v]),
            sca(DimensionVector::LENGTH)
        );
    }

    /// magnitude of a Point3<Length> must return Scalar<Length>, not Real.
    /// (vector_quantity_dimension must handle Type::Point in addition to Type::Vector.)
    #[test]
    fn magnitude_of_point3_is_quantity_scalar() {
        let p = typed(Type::Point {
            n: 3,
            quantity: Box::new(sca(DimensionVector::LENGTH)),
        });
        assert_eq!(
            result_type_of("magnitude", &[p]),
            sca(DimensionVector::LENGTH)
        );
    }

    /// dot/cross/outer pass through vector_quantity_dimension (via arg_vector_quantity),
    /// so Point operands now yield the correct quantity dimension rather than DIMENSIONLESS.
    /// dot(Point3<L>, Point3<L>) → Scalar<L²> — documents the widened scope of the helper.
    #[test]
    fn dot_of_point3_uses_point_quantity_dimension() {
        let p = typed(Type::Point {
            n: 3,
            quantity: Box::new(sca(DimensionVector::LENGTH)),
        });
        assert_eq!(
            result_type_of("dot", &[p.clone(), p]),
            sca(DimensionVector::LENGTH.mul(&DimensionVector::LENGTH))
        );
    }

    /// outer is a rank-2 Tensor whose quantity is Q1·Q2 and whose n is the
    /// column count (second-arg N): outer(Vec<2,L>, Vec<3,F>) →
    /// Tensor{rank:2, n:3, Scalar<L·F>}.
    #[test]
    fn outer_is_rank2_tensor_with_product_quantity() {
        let a = typed(vecq(2, DimensionVector::LENGTH));
        let b = typed(vecq(3, DimensionVector::FORCE));
        assert_eq!(
            result_type_of("outer", &[a, b]),
            Type::Tensor {
                rank: 2,
                n: 3,
                quantity: Box::new(sca(DimensionVector::LENGTH.mul(&DimensionVector::FORCE)))
            }
        );
    }

    // ── Operation result-type: matrix ops ────────────────────────────────────
    // (task 4182 δ, step-7 RED / step-8 GREEN)

    /// `Type::Tensor { rank: 2, n, quantity: Scalar<dim> }` shorthand for tests
    /// (a square N×N matrix with a dimensioned quantity).
    fn tenq(n: usize, dim: DimensionVector) -> Type {
        Type::Tensor {
            rank: 2,
            n,
            quantity: Box::new(sca(dim)),
        }
    }

    /// determinant of an N×N matrix raises the quantity to the Nth power:
    /// determinant(Tensor<2,4,Length>) → Scalar<Length⁴> (`Q.pow(4)`).
    #[test]
    fn determinant_of_4x4_length_is_length_pow4() {
        let m = typed(tenq(4, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("determinant", &[m]),
            sca(DimensionVector::LENGTH.pow(4))
        );
    }

    /// determinant of a 2×2 Length matrix → Scalar<Area> (`Q.pow(2)` == AREA).
    #[test]
    fn determinant_of_2x2_length_is_area() {
        let m = typed(tenq(2, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("determinant", &[m]),
            sca(DimensionVector::AREA),
            "determinant of a 2x2 Length matrix must be Scalar<Area> (Length²)"
        );
    }

    /// N is read from `Type::Tensor{n}`: a 5×5 Length matrix → Scalar<Length⁵>.
    #[test]
    fn determinant_reads_n_from_tensor_shape() {
        let m = typed(tenq(5, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("determinant", &[m]),
            sca(DimensionVector::LENGTH.pow(5)),
            "determinant must read N from Type::Tensor.n (5×5 → Length⁵)"
        );
    }

    /// `determinant`, kind-preserving degrade (amendment: reviewer robustness).
    /// When the matrix shape N is NOT statically known (`arg_matrix_n` → 0, e.g.
    /// a shape-erased `Tensor{n:0}` from `matrix(non_literal_rows)`) but the
    /// quantity IS dimensioned, the result must stay a `Type::Scalar` variant —
    /// NEVER collapse to `Type::dimensionless_scalar()` via `Q.pow(0)` = DIMENSIONLESS. Eval
    /// operates on the concrete matrix and yields a dimensioned
    /// `Value::Scalar<Q^N>`, so a `Real` cell type would kind-flip and risk a
    /// runtime `TypeKindMismatch` (the D7 hazard). The exponent is unrecoverable
    /// without N; the KIND is what the two-way boundary requires.
    #[test]
    fn determinant_unknown_n_dimensioned_q_degrades_to_scalar_not_real() {
        // A shape-erased rank-2 Tensor of Length (n = 0 ⇒ N unknown).
        let m = typed(Type::Tensor {
            rank: 2,
            n: 0,
            quantity: Box::new(sca(DimensionVector::LENGTH)),
        });
        let result = result_type_of("determinant", &[m]);
        assert!(
            matches!(result, Type::Scalar { .. }),
            "determinant with unknown N but dimensioned Q must stay a Scalar variant \
             (D7 kind-preserving degrade), got {result:?}"
        );
    }

    /// The dimensionless companion to the degrade case: unknown N AND a
    /// dimensionless matrix must stay `Type::dimensionless_scalar()` (eval yields `Value::Real` for
    /// a dimensionless determinant), so the degrade must NOT over-correct EVERY
    /// unknown-N case to Scalar — only the dimensioned one.
    #[test]
    fn determinant_unknown_n_dimensionless_stays_real() {
        let m = typed(ten_real(0));
        assert_eq!(
            result_type_of("determinant", &[m]),
            Type::dimensionless_scalar(),
            "determinant with unknown N and dimensionless Q must stay Real"
        );
    }

    /// inverse negates the quantity dimension: inverse(Tensor<2,3,Length>) →
    /// Tensor<2,3,Scalar<Length⁻¹>> (`DIMENSIONLESS.div(Q)`), shape preserved.
    #[test]
    fn inverse_of_length_matrix_is_inverse_length_tensor() {
        let m = typed(tenq(3, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("inverse", &[m]),
            Type::Tensor {
                rank: 2,
                n: 3,
                quantity: Box::new(sca(
                    DimensionVector::DIMENSIONLESS.div(&DimensionVector::LENGTH)
                ))
            }
        );
    }

    /// transpose is identity over the Tensor type (shape + quantity preserved).
    #[test]
    fn transpose_is_identity_over_tensor() {
        let m = tenq(3, DimensionVector::LENGTH);
        assert_eq!(
            result_type_of("transpose", &[typed(m.clone())]),
            m,
            "transpose(Tensor<2,N,Q>) must be the identical Tensor<2,N,Q>"
        );
    }

    /// trace sums the diagonal → a single quantity scalar:
    /// trace(Tensor<2,N,Q>) → Scalar<Q>.
    #[test]
    fn trace_is_quantity_scalar() {
        let m = typed(tenq(3, DimensionVector::LENGTH));
        assert_eq!(result_type_of("trace", &[m]), sca(DimensionVector::LENGTH));
    }

    // ── Operation result-type: spectral ops ──────────────────────────────────
    // (task 4182 δ, step-9 RED / step-10 GREEN)

    /// A `Type::Tensor { rank: 2, n, quantity: Real }` shorthand — a
    /// dimensionless N×N matrix.
    fn ten_real(n: usize) -> Type {
        Type::Tensor {
            rank: 2,
            n,
            quantity: Box::new(Type::dimensionless_scalar()),
        }
    }

    /// eigenvalues returns a List of the matrix quantity scalar:
    /// eigenvalues(Tensor<2,N,Length>) → List(Scalar<Length>).
    #[test]
    fn eigenvalues_of_length_matrix_is_list_of_scalar() {
        let m = typed(tenq(3, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("eigenvalues", &[m]),
            Type::List(Box::new(sca(DimensionVector::LENGTH)))
        );
    }

    /// eigenvalues of a dimensionless matrix → List(Real) (NOT
    /// List(Scalar{DIMENSIONLESS})), so the eval'd Value::List<Real> matches
    /// under value_type_kind_matches.
    #[test]
    fn eigenvalues_of_dimensionless_matrix_is_list_of_real() {
        assert_eq!(
            result_type_of("eigenvalues", &[typed(ten_real(3))]),
            Type::List(Box::new(Type::dimensionless_scalar()))
        );
    }

    /// complex_eigenvalues returns a List of Complex<quantity>:
    /// complex_eigenvalues(Tensor<2,N,Length>) → List(Complex(Scalar<Length>)).
    #[test]
    fn complex_eigenvalues_of_length_matrix_is_list_of_complex_scalar() {
        let m = typed(tenq(3, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("complex_eigenvalues", &[m]),
            Type::List(Box::new(Type::Complex(Box::new(sca(
                DimensionVector::LENGTH
            )))))
        );
    }

    /// complex_eigenvalues of a dimensionless matrix → List(Complex(Real)).
    #[test]
    fn complex_eigenvalues_of_dimensionless_matrix_is_list_of_complex_real() {
        assert_eq!(
            result_type_of("complex_eigenvalues", &[typed(ten_real(3))]),
            Type::List(Box::new(Type::Complex(Box::new(
                Type::dimensionless_scalar()
            ))))
        );
    }

    /// The result KIND is `Type::List`, never the first-arg Tensor — so the
    /// eval'd `Value::List` passes `value_type_kind_matches` (the D7-style kind
    /// guard).
    #[test]
    fn spectral_results_are_list_kind_not_tensor() {
        let m = typed(tenq(4, DimensionVector::LENGTH));
        assert!(
            matches!(
                result_type_of("eigenvalues", std::slice::from_ref(&m)),
                Type::List(_)
            ),
            "eigenvalues must be a Type::List, not the first-arg Tensor"
        );
        assert!(
            matches!(result_type_of("complex_eigenvalues", &[m]), Type::List(_)),
            "complex_eigenvalues must be a Type::List, not the first-arg Tensor"
        );
    }

    // ── Operation result-type: complex fns ───────────────────────────────────
    // (task 4182 δ, step-11 RED / step-12 GREEN)

    /// `complex(re, im)` wraps the operand type in Complex:
    /// complex(Scalar<Length>, Scalar<Length>) → Complex<Scalar<Length>>.
    #[test]
    fn complex_of_scalars_is_complex_scalar() {
        let re = typed(sca(DimensionVector::LENGTH));
        let im = typed(sca(DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("complex", &[re, im]),
            Type::Complex(Box::new(sca(DimensionVector::LENGTH)))
        );
    }

    /// complex(Real, Real) → Complex<Real> (dimensionless operands preserved,
    /// NOT lifted to Scalar{DIMENSIONLESS}).
    #[test]
    fn complex_of_reals_is_complex_real() {
        assert_eq!(
            result_type_of("complex", &[real_elem(1.0), real_elem(2.0)]),
            Type::Complex(Box::new(Type::dimensionless_scalar()))
        );
    }

    /// real strips the Complex to its inner quantity:
    /// real(Complex<Length>) → Scalar<Length>.
    #[test]
    fn real_strips_complex_to_inner() {
        let z = typed(Type::Complex(Box::new(sca(DimensionVector::LENGTH))));
        assert_eq!(result_type_of("real", &[z]), sca(DimensionVector::LENGTH));
    }

    /// imag strips the Complex to its inner quantity:
    /// imag(Complex<Length>) → Scalar<Length>.
    #[test]
    fn imag_strips_complex_to_inner() {
        let z = typed(Type::Complex(Box::new(sca(DimensionVector::LENGTH))));
        assert_eq!(result_type_of("imag", &[z]), sca(DimensionVector::LENGTH));
    }

    /// conjugate is identity over the Complex type:
    /// conjugate(Complex<Length>) → Complex<Length>.
    #[test]
    fn conjugate_is_identity_over_complex() {
        let z = Type::Complex(Box::new(sca(DimensionVector::LENGTH)));
        assert_eq!(result_type_of("conjugate", &[typed(z.clone())]), z);
    }

    /// complex_magnitude collapses a Complex to its inner quantity scalar:
    /// complex_magnitude(Complex<Length>) → Scalar<Length>.
    #[test]
    fn complex_magnitude_is_inner_scalar() {
        let z = typed(Type::Complex(Box::new(sca(DimensionVector::LENGTH))));
        assert_eq!(
            result_type_of("complex_magnitude", &[z]),
            sca(DimensionVector::LENGTH)
        );
    }

    /// phase / arg return an Angle (== Type::angle() == Scalar{ANGLE}) regardless
    /// of the operand quantity.
    #[test]
    fn phase_and_arg_are_angle() {
        let z = typed(Type::Complex(Box::new(sca(DimensionVector::LENGTH))));
        assert_eq!(
            result_type_of("phase", std::slice::from_ref(&z)),
            Type::angle()
        );
        assert_eq!(result_type_of("arg", &[z]), Type::angle());
    }

    // ── Transcendental result-type contract (task 4352) ──────────────────────

    /// `asin`/`acos`/`atan`/`atan2` return `Type::angle()` regardless of the
    /// argument dimension. LOAD-BEARING: without the step-4 arm these hit the
    /// `_ => dimensionless_scalar()` fallback, which is wrong (ANGLE ≠ DIMENSIONLESS).
    #[test]
    fn asin_acos_atan_atan2_are_angle() {
        let r = real_elem(0.5);
        assert_eq!(
            result_type_of("asin", std::slice::from_ref(&r)),
            Type::angle(),
            "asin must return Type::angle()"
        );
        assert_eq!(
            result_type_of("acos", std::slice::from_ref(&r)),
            Type::angle(),
            "acos must return Type::angle()"
        );
        assert_eq!(
            result_type_of("atan", std::slice::from_ref(&r)),
            Type::angle(),
            "atan must return Type::angle()"
        );
        // atan2 takes two args
        assert_eq!(
            result_type_of("atan2", &[real_elem(1.0), real_elem(1.0)]),
            Type::angle(),
            "atan2 must return Type::angle()"
        );
    }

    /// `sin`/`cos`/`tan`/`exp`/`log` return a dimensionless Scalar. The contract
    /// is arg-INDEPENDENT: sin/cos/tan are passed an ANGLE arg (proof of
    /// dimension-independence — a first-arg fallback would give Scalar<ANGLE>).
    /// exp/log use a Real arg (contract pin; they Undef on a dimensioned arg in
    /// eval, so dimensionless is the correct call-site). GREEN-stable via the
    /// `_ => dimensionless_scalar()` fallback; the step-4 explicit arms are
    /// defensive-only — no test can distinguish them from the fallback (both
    /// yield `Type::dimensionless_scalar()`), but they state the intent explicitly.
    #[test]
    fn sin_cos_tan_exp_log_are_real() {
        let angle_arg = typed(sca(DimensionVector::ANGLE));
        assert_eq!(
            result_type_of("sin", std::slice::from_ref(&angle_arg)),
            Type::dimensionless_scalar(),
            "sin(Angle) must return a dimensionless Scalar (not Scalar<ANGLE>)"
        );
        assert_eq!(
            result_type_of("cos", std::slice::from_ref(&angle_arg)),
            Type::dimensionless_scalar(),
            "cos(Angle) must return a dimensionless Scalar (not Scalar<ANGLE>)"
        );
        assert_eq!(
            result_type_of("tan", std::slice::from_ref(&angle_arg)),
            Type::dimensionless_scalar(),
            "tan(Angle) must return a dimensionless Scalar (not Scalar<ANGLE>)"
        );
        assert_eq!(
            result_type_of("exp", &[real_elem(2.0)]),
            Type::dimensionless_scalar(),
            "exp must return a dimensionless Scalar"
        );
        assert_eq!(
            result_type_of("log", &[real_elem(std::f64::consts::E)]),
            Type::dimensionless_scalar(),
            "log must return a dimensionless Scalar"
        );
    }

    // ── W1: min/max of Field arg reduces to codomain scalar (task #4629) ──────
    //
    // When arg0 is `Type::Field { codomain }`, min/max must return the REDUCED
    // scalar mirroring eval's field_reductions.rs::compute_extremum path:
    //   Scalar codomain → scalar_or_real(dim)          (via wrap_codomain)
    //   Vector/Tensor codomain → scalar_or_real(Q)      (via magnitude_codomain → wrap_codomain)
    //
    // RED (step-1): the current `"min"|"max"|"clamp"|"lerp"` arm is identity —
    // it clones arg0's result_type (Field) instead of reducing the codomain.
    // GREEN (step-2): the arm splits — Field arg → reduce_field_codomain().

    /// Helper: a compiled arg typed as `Field<Real, codomain>`.
    /// Domain is Real (immaterial for min/max reduction typing — only codomain counts).
    fn field_with_codomain(codomain: Type) -> CompiledExpr {
        typed(Type::Field {
            domain: Box::new(Type::dimensionless_scalar()),
            codomain: Box::new(codomain),
        })
    }

    /// max(Field<_, Scalar<PRESSURE>>) must reduce to Scalar<PRESSURE>,
    /// mirroring wrap_codomain (dimensioned Scalar → Scalar<dim>).
    ///
    /// RED: current arm returns Type::Field (identity).
    #[test]
    fn max_of_field_with_scalar_pressure_codomain_reduces_to_scalar_pressure() {
        let f = field_with_codomain(sca(DimensionVector::PRESSURE));
        assert_eq!(
            result_type_of("max", &[f]),
            sca(DimensionVector::PRESSURE),
            "max(Field<_,Scalar<PRESSURE>>) must reduce to Scalar<PRESSURE>"
        );
    }

    /// max(Field<_, Real>) must reduce to Real (dimensionless codomain),
    /// mirroring wrap_codomain (dimensionless → Value::Real → Type::dimensionless_scalar()).
    ///
    /// RED: current arm returns Type::Field (identity).
    #[test]
    fn max_of_field_with_real_codomain_reduces_to_real() {
        let f = field_with_codomain(Type::dimensionless_scalar());
        assert_eq!(
            result_type_of("max", &[f]),
            Type::dimensionless_scalar(),
            "max(Field<_,Real>) must reduce to Real (dimensionless)"
        );
    }

    /// max(Field<_, Vector{Scalar<PRESSURE>}>) must reduce to Scalar<PRESSURE>,
    /// mirroring magnitude_codomain (Vector → element quantity) + wrap_codomain.
    ///
    /// RED: current arm returns Type::Field (identity).
    #[test]
    fn max_of_field_with_vector_pressure_codomain_reduces_to_scalar_pressure() {
        let f = field_with_codomain(vecq(3, DimensionVector::PRESSURE));
        assert_eq!(
            result_type_of("max", &[f]),
            sca(DimensionVector::PRESSURE),
            "max(Field<_,Vector{{Scalar<PRESSURE>}}>) must reduce to Scalar<PRESSURE>"
        );
    }

    /// max(Field<_, Tensor<2,3,Real>>) must reduce to Real — magnitude_codomain
    /// returns the element type (Real = dimensionless), wrap_codomain → Value::Real.
    ///
    /// RED: current arm returns Type::Field (identity).
    #[test]
    fn max_of_field_with_tensor_real_codomain_reduces_to_real() {
        let f = field_with_codomain(Type::Tensor {
            rank: 2,
            n: 3,
            quantity: Box::new(Type::dimensionless_scalar()),
        });
        assert_eq!(
            result_type_of("max", &[f]),
            Type::dimensionless_scalar(),
            "max(Field<_,Tensor<2,3,Real>>) must reduce to Real (dimensionless element quantity)"
        );
    }

    /// min(Field<_, Scalar<PRESSURE>>) must reduce to Scalar<PRESSURE>.
    /// Symmetric with the max test — both share compute_extremum.
    ///
    /// RED: current arm returns Type::Field (identity).
    #[test]
    fn min_of_field_with_scalar_pressure_codomain_reduces_to_scalar_pressure() {
        let f = field_with_codomain(sca(DimensionVector::PRESSURE));
        assert_eq!(
            result_type_of("min", &[f]),
            sca(DimensionVector::PRESSURE),
            "min(Field<_,Scalar<PRESSURE>>) must reduce to Scalar<PRESSURE>"
        );
    }

    /// min(Field<_, Real>) must reduce to Real.
    ///
    /// RED: current arm returns Type::Field (identity).
    #[test]
    fn min_of_field_with_real_codomain_reduces_to_real() {
        let f = field_with_codomain(Type::dimensionless_scalar());
        assert_eq!(
            result_type_of("min", &[f]),
            Type::dimensionless_scalar(),
            "min(Field<_,Real>) must reduce to Real"
        );
    }

    /// PARITY: max(Field<_, Matrix<3,3,Real>>) must type as `Type::dimensionless_scalar()`
    /// (the defensive branch in `reduce_field_codomain`), matching eval's behaviour:
    /// `magnitude_codomain` returns `None` for Matrix codomains, so `compute_extremum`
    /// falls back to `wrap_codomain` → `Value::Real` (dimensionless).
    ///
    /// Pinning this compile/eval parity means a future change that adds Frobenius
    /// reduction for Matrix codomains to `magnitude_codomain` will also need to update
    /// `reduce_field_codomain` — the test will turn RED, surfacing the divergence.
    #[test]
    fn max_of_field_with_matrix_codomain_reduces_to_real_defensive_branch() {
        let f = field_with_codomain(Type::Matrix {
            m: 3,
            n: 3,
            quantity: Box::new(Type::dimensionless_scalar()),
        });
        assert_eq!(
            result_type_of("max", &[f]),
            Type::dimensionless_scalar(),
            "max(Field<_,Matrix<3,3,Real>>) must reduce to Real (defensive branch mirrors \
             magnitude_codomain None → wrap_codomain → Value::Real)"
        );
    }

    /// REGRESSION: scalar combine form stays identity after the Field-reduce split.
    /// max(Scalar<Length>, Scalar<Length>) → Scalar<Length> (first arg is NOT a Field).
    /// This test MUST stay GREEN in both step-1 (RED) and step-2 (GREEN).
    #[test]
    fn min_max_scalar_combine_stays_identity_after_field_reduce_split() {
        assert_eq!(
            result_type_of("max", &[length_elem(1.0), length_elem(2.0)]),
            sca(DimensionVector::LENGTH),
            "max(Length, Length) must stay Scalar<Length> (scalar combine, not field reduction)"
        );
        assert_eq!(
            result_type_of("min", &[length_elem(1.0), length_elem(2.0)]),
            sca(DimensionVector::LENGTH),
            "min(Length, Length) must stay Scalar<Length> (scalar combine)"
        );
        assert_eq!(
            result_type_of("max", &[real_elem(1.0), real_elem(2.0)]),
            Type::dimensionless_scalar(),
            "max(Real, Real) must stay Real (kind-preserving identity)"
        );
    }

    // ── Forward-trig argument-dimension check ────────────────────────────────

    fn trig_call_span() -> reify_core::SourceSpan {
        reify_core::SourceSpan::new(0, 10)
    }

    /// Assert `name(arg)` pushes exactly one `ArgTypeMismatch` Error whose
    /// message names the builtin and the word `Angle`, labelled at the call span.
    fn assert_single_trig_rejection(name: &str, arg: CompiledExpr) {
        let span = trig_call_span();
        let mut diagnostics = Vec::new();
        check_forward_trig_arg_dimensions(name, &[arg], span, &mut diagnostics);

        assert_eq!(
            diagnostics.len(),
            1,
            "{name}(<dimensioned>) must push exactly ONE diagnostic, got {diagnostics:?}"
        );
        let d = &diagnostics[0];
        assert_eq!(
            d.code,
            Some(reify_core::DiagnosticCode::ArgTypeMismatch),
            "{name}: diagnostic must reuse DiagnosticCode::ArgTypeMismatch"
        );
        assert_eq!(
            d.severity,
            reify_core::Severity::Error,
            "{name}: diagnostic must be Error severity"
        );
        assert!(
            d.message.contains(name),
            "{name}: message must name the builtin, got {:?}",
            d.message
        );
        assert!(
            d.message.contains("Angle"),
            "{name}: message must mention `Angle`, got {:?}",
            d.message
        );
        let label = d
            .labels
            .first()
            .unwrap_or_else(|| panic!("{name}: diagnostic must carry a label"));
        assert_eq!(
            label.span, span,
            "{name}: label must be anchored at the passed call span"
        );
    }

    /// `sin(5.0mm)` — LENGTH argument is rejected.
    #[test]
    fn sin_rejects_length_dimensioned_argument() {
        assert_single_trig_rejection("sin", length_elem(0.005));
    }

    /// `cos(5.0mm)` — LENGTH argument is rejected.
    #[test]
    fn cos_rejects_length_dimensioned_argument() {
        assert_single_trig_rejection("cos", length_elem(0.005));
    }

    /// `tan(5.0mm)` — LENGTH argument is rejected.
    #[test]
    fn tan_rejects_length_dimensioned_argument() {
        assert_single_trig_rejection("tan", length_elem(0.005));
    }

    /// `sin(2.0kg)` — MASS argument is rejected too. Pins that the rule is
    /// "any dimensioned non-ANGLE scalar", not a LENGTH special case.
    #[test]
    fn sin_rejects_mass_dimensioned_argument_not_just_length() {
        assert_single_trig_rejection("sin", mass_elem(2.0));
    }

    fn assert_no_trig_diagnostic(name: &str, args: &[CompiledExpr], why: &str) {
        let mut diagnostics = Vec::new();
        check_forward_trig_arg_dimensions(name, args, trig_call_span(), &mut diagnostics);
        assert!(
            diagnostics.is_empty(),
            "{name}: {why} must push nothing, got {diagnostics:?}"
        );
    }

    /// A zero-arg call is an arity problem, not a dimension mismatch.
    #[test]
    fn forward_trig_with_no_args_pushes_nothing() {
        assert_no_trig_diagnostic("sin", &[], "an empty arg list");
    }

    /// Gradualism: poison and unresolved args pass silently, including a
    /// `Scalar<Q>` whose dimension is unresolved inside a generic fn body.
    #[test]
    fn forward_trig_skips_unresolved_args() {
        let typed = |ty: Type| CompiledExpr::literal(Value::Undef, ty);
        assert_no_trig_diagnostic("cos", &[typed(Type::Error)], "a Type::Error arg");
        assert_no_trig_diagnostic(
            "tan",
            &[typed(Type::TypeParam("T".to_string()))],
            "a Type::TypeParam arg",
        );
        assert_no_trig_diagnostic(
            "sin",
            &[typed(Type::ScalarParam("Q".to_string()))],
            "a Type::ScalarParam arg",
        );
    }

    /// Only `FORWARD_TRIG_NAMES` are gated: a dimensioned arg to `exp` or
    /// `atan` passes here.
    #[test]
    fn non_forward_trig_names_are_not_checked() {
        assert_no_trig_diagnostic("exp", &[length_elem(0.005)], "exp(Length)");
        assert_no_trig_diagnostic("atan", &[length_elem(0.005)], "atan(Length)");
    }

    // ── Result-dimension overflow (task 9796) ────────────────────────────────

    /// `LENGTH` to the rational power `num/den`, which must not overflow.
    fn length_pow(num: i16, den: i16) -> DimensionVector {
        DimensionVector::LENGTH
            .checked_pow_rational(Rational::new(num, den))
            .expect("a small power of LENGTH does not overflow")
    }

    /// The root of `Length^(253/32004)` needs denominator 64008.
    #[test]
    fn sqrt_whose_result_dimension_overflows_is_err() {
        assert_eq!(
            math_fn_result_type("sqrt", &[typed(sca(length_pow(253, 32004)))]),
            Err(ResultDimensionOverflow)
        );
    }

    /// `Length^(68/1147)` times `Length^(1/41)` needs denominator 47027.
    #[test]
    fn dot_whose_result_dimension_overflows_is_err() {
        let a = typed(vecq(3, length_pow(68, 1147)));
        let b = typed(vecq(3, length_pow(1, 41)));
        assert_eq!(
            math_fn_result_type("dot", &[a, b]),
            Err(ResultDimensionOverflow)
        );
    }

    /// A 3×3 of `Length^16129` has a determinant of `Length^48387`.
    #[test]
    fn determinant_whose_result_dimension_overflows_is_err() {
        let m = typed(tenq(3, length_pow(16129, 1)));
        assert_eq!(
            math_fn_result_type("determinant", &[m]),
            Err(ResultDimensionOverflow)
        );
    }

    /// An order beyond `i8` keeps its full power (a 128×128 Length matrix has
    /// a determinant of `Length^128`); an order beyond `i16` overflows.
    #[test]
    fn determinant_order_is_read_at_i16_width() {
        let order_128 = typed(tenq(128, DimensionVector::LENGTH));
        assert_eq!(
            result_type_of("determinant", &[order_128]),
            sca(length_pow(128, 1))
        );
        let order_32768 = typed(tenq(32768, DimensionVector::LENGTH));
        assert_eq!(
            math_fn_result_type("determinant", &[order_32768]),
            Err(ResultDimensionOverflow)
        );
    }
}
