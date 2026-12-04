//! Expression compilation and the `Type::Error` anti-cascade sentinel.
//!
//! # Poison policy (task-448 / task-1912 / task-1921 / task-1969)
//!
//! `Type::Error` is the poison-value sentinel for type-inference failure. Any
//! producer site that emits a `Severity::Error` diagnostic for a truly
//! unrecoverable type-inference failure must pair it with a `Type::Error`
//! result so consumer guards (`type_compat::implicitly_converts_to`,
//! `type_compat::type_compatible`, `type_compat::infer_binop_type`) can
//! short-circuit and suppress cascading diagnostics.
//!
//! ## Canonical producer helpers
//!
//! `make_poison_literal(diagnostics, diagnostic)` constructs the diagnostic,
//! pushes it into the queue, and returns
//! `CompiledExpr::literal(Value::Undef, Type::Error)`.  The "push paired with
//! poison" invariant is enforced **by construction**: the caller passes the
//! `Diagnostic` value directly so there is no separate push step to accidentally
//! omit.  A `debug_assert!` on the diagnostic's severity catches callers that
//! mistakenly pass a `Warning` or `Info` value.
//!
//! `make_poison_type(diagnostics, diagnostic)` is the parallel helper for
//! ICE-path producer sites that assign a `Type` to a local variable rather than
//! returning a `CompiledExpr`.  It carries the same by-construction invariant.
//! `grep "make_poison_"` finds every producer site uniformly.
//!
//! ## Consumer propagation helper
//!
//! `propagate_poison()` returns `CompiledExpr::literal(Value::Undef, Type::Error)`
//! without any `debug_assert!`.  It is for consumer sites that propagate an
//! already-existing `Type::Error` without emitting a new diagnostic, making
//! producer vs. consumer sites grep-distinct.
//!
//! ## Intentional non-Error fallbacks
//!
//! Some producers emit a diagnostic but return a non-`Type::Error` fallback
//! because the fallback type is semantically correct for downstream checks
//! (e.g. `Type::Bool` for determinacy predicates, `Type::String` for meta-block
//! access, `Type::Enum(name)` for unknown enum variants).  For the authoritative
//! enumeration and rationale see
//! `crates/reify-compiler/tests/expr_error_sentinel_tests.rs` (task-1921).
//!
//! All other `Value::Undef`-returning error branches route through
//! `make_poison_literal` per the audit in task-1921.

use super::*;

// The compiler's single entry point into the builtin-signature registry
// (task #6001 α). Named explicitly rather than reached via `super::*` because
// `builtin_registry` is deliberately NOT glob-re-exported in `lib.rs` — one
// module, one call site, one seam. `registry_owns` is that same seam's cheap
// name-only precheck — see the ladder arm below for why the call site needs it.
use crate::builtin_registry::{registry_owns, registry_result_type};
use crate::datum_projection::{
    datum_projection_result_type, datum_projection_unavailable_hint, DatumProjectionResolution,
    DATUM_PROJECTION_MEMBERS,
};
use crate::trajectory_signatures::trajectory_scalar_intrinsic_result_type;
use crate::type_compat::MulDivRefusal;
use crate::source_unit_paths::{self, NotAPath};
use reify_core::overload::slot_matches_wildcard_tier;

/// Return a `CompiledExpr` poison literal (`Value::Undef, Type::Error`) for
/// use at any producer site that emits a `Severity::Error` diagnostic.
///
/// # Anti-cascade contract (task-448 / task-1912 / task-1921)
///
/// `Type::Error` is the poison-value sentinel: once a sub-expression is typed
/// as `Type::Error`, consumer guards in `type_compat.rs`
/// (`implicitly_converts_to`, `type_compatible`, `infer_binop_type`) and in
/// `expr.rs` (aggregation, index-access, quantifier) short-circuit and avoid
/// emitting cascading type-mismatch diagnostics on top of the root-cause error.
///
/// # By-construction invariant (task-1969)
///
/// The caller passes a pre-constructed `Diagnostic` directly; this helper
/// pushes it into the queue and then returns the poison literal.  The
/// "push paired with poison" invariant is therefore enforced **by construction**
/// rather than by a post-hoc `debug_assert!` over queue indices.
///
/// A `debug_assert!` on the diagnostic's severity catches callers that
/// mistakenly pass a `Warning` or `Info` diagnostic.  `#[track_caller]`
/// ensures a failing assert points to the producer site, not this body.
///
/// All producer sites that return `Type::Error` **and** emit their own
/// diagnostic should route through this helper.  Consumer sites that propagate
/// an existing `Type::Error` without emitting a new diagnostic should use
/// [`propagate_poison`] instead.  ICE-path producer sites that assign a `Type`
/// to a local variable route through the parallel [`make_poison_type`] helper.
#[track_caller]
pub(crate) fn make_poison_literal(
    diagnostics: &mut Vec<Diagnostic>,
    diagnostic: Diagnostic,
) -> CompiledExpr {
    debug_assert!(
        diagnostic.severity == Severity::Error,
        "make_poison_literal requires a Severity::Error diagnostic; \
         got severity={:?} — did you pass a Warning or Info by mistake?",
        diagnostic.severity,
    );
    diagnostics.push(diagnostic);
    CompiledExpr::literal(Value::Undef, Type::Error)
}

/// Build the missing-key poison for a keyed-sub access whose string-literal key
/// is not in the sub's author-assigned key set (`vents["ghost"]`, ghost ∉ keys;
/// task 3931 γ, spec §3.4).
///
/// Shared by BOTH keyed branches — the member-access form
/// (`keyed_sub["key"].member`) and the bare-access form (`keyed_sub["key"]`) —
/// so the message and label text live in ONE place and cannot drift between the
/// two copies (amend, suggestion 3). Emits the named diagnostic and returns an
/// `Undef` literal typed `result_type` (the accessed member's static type for
/// the member form, the element `StructureRef` for the bare form, or
/// `Type::Error` when unknown): a clean eval-graph failure, never a panic.
pub(crate) fn keyed_missing_key_poison(
    diagnostics: &mut Vec<Diagnostic>,
    sub_name: &str,
    key: &str,
    span: reify_core::SourceSpan,
    result_type: Type,
) -> CompiledExpr {
    diagnostics.push(
        Diagnostic::error(format!("no keyed member '{key}' in keyed sub '{sub_name}'"))
            .with_label(DiagnosticLabel::new(span, "no such key")),
    );
    CompiledExpr::literal(Value::Undef, result_type)
}

/// Build the computed-index poison for a keyed-sub access whose index is not a
/// string literal (`vents[which]`; computed keyed indices are deferred to a
/// follow-up, PRD §6).
///
/// Shared by both keyed branches (member-access and bare-access) so the
/// "unsupported in v1" message and label text live in ONE place (amend,
/// suggestion 3). Emits the named diagnostic and returns an `Undef` literal
/// typed `result_type`.
pub(crate) fn keyed_computed_index_poison(
    diagnostics: &mut Vec<Diagnostic>,
    sub_name: &str,
    span: reify_core::SourceSpan,
    result_type: Type,
) -> CompiledExpr {
    diagnostics.push(
        Diagnostic::error(format!(
            "computed keyed index on '{sub_name}' is not supported in v1; use a string-literal key"
        ))
        .with_label(DiagnosticLabel::new(span, "computed key unsupported")),
    );
    CompiledExpr::literal(Value::Undef, result_type)
}

/// A parameter the structure declares: a `Param` cell, or an `Auto` cell whose
/// visibility says param. This is the structure-ctor branch's view (b); its
/// comment there says why a `Private` `Auto` cell is read as an auto `let`.
pub(crate) fn is_declared_param(cell: &ValueCellDecl) -> bool {
    match cell.kind {
        ValueCellKind::Param => true,
        ValueCellKind::Auto { .. } => cell.visibility == Visibility::Public,
        _ => false,
    }
}

/// Return a `Type::Error` poison sentinel for ICE-path producer sites that
/// assign a `Type` to a local variable rather than returning a `CompiledExpr`.
///
/// Mirrors [`make_poison_literal`] for the Type-level ICE-path fallbacks
/// (range-no-bounds, match-no-arms, unresolved-sub-member-type, non-collection
/// iteration, non-collection index) so that all producer sites route through a
/// helper and `grep "make_poison_"` finds every producer site uniformly.
///
/// Applies the same by-construction invariant as [`make_poison_literal`]: the
/// caller passes the `Diagnostic` directly; this helper pushes it and returns
/// `Type::Error`.  `debug_assert!` checks severity; `#[track_caller]` ensures
/// a failing assert blames the producer site.
#[track_caller]
fn make_poison_type(diagnostics: &mut Vec<Diagnostic>, diagnostic: Diagnostic) -> Type {
    debug_assert!(
        diagnostic.severity == Severity::Error,
        "make_poison_type requires a Severity::Error diagnostic; \
         got severity={:?} — did you pass a Warning or Info by mistake?",
        diagnostic.severity,
    );
    diagnostics.push(diagnostic);
    Type::Error
}

/// Emit the canonical `ArithOperandKind` diagnostic — "operator `{op}` is
/// undefined for operand kinds `{left}` and `{right}`", plus "; write
/// vector(d)" when either operand is a `Direction`
/// ([`direction_operators::arith_operand_hint`]), labeled "unsupported operand
/// kinds" — via [`make_poison_type`], poisoning to `Type::Error`.
///
/// Shared by the Add/Sub dimensioned-Complex guard and the Mul/Div guard
/// (task compiler-type-hygiene β2/5163) so the message/label form has one
/// source of truth instead of diverging by copy as more binop operand-kind
/// guards accrete.
fn poison_arith_operand_kind(
    diagnostics: &mut Vec<Diagnostic>,
    op: &str,
    left_ty: &Type,
    right_ty: &Type,
    span: reify_core::SourceSpan,
) -> Type {
    let hint = direction_operators::arith_operand_hint(left_ty, right_ty)
        .map_or(String::new(), |hint| format!("; {hint}"));
    make_poison_type(
        diagnostics,
        Diagnostic::error(format!(
            "operator `{op}` is undefined for operand kinds `{left_ty}` and `{right_ty}`{hint}",
        ))
        .with_code(DiagnosticCode::ArithOperandKind)
        .with_label(DiagnosticLabel::new(span, "unsupported operand kinds")),
    )
}

/// Emit the `DimensionExponentOverflow` diagnostic for a `*`/`/` whose
/// combined dimension has an exponent that does not fit `Rational`, labeled on
/// the operator node, via [`make_poison_type`], poisoning to `Type::Error`.
fn poison_dimension_overflow(
    diagnostics: &mut Vec<Diagnostic>,
    op: &str,
    left_ty: &Type,
    right_ty: &Type,
    span: reify_core::SourceSpan,
) -> Type {
    make_poison_type(
        diagnostics,
        Diagnostic::error(format!(
            "the combined dimension of `{left_ty}` {op} `{right_ty}` has an exponent out of range",
        ))
        .with_code(DiagnosticCode::DimensionExponentOverflow)
        .with_label(DiagnosticLabel::new(
            span,
            "combined dimension out of range",
        )),
    )
}

/// Emit the `DimensionExponentOverflow` diagnostic for a math builtin call
/// whose result dimension has an exponent that does not fit `Rational`,
/// naming the builtin and its argument types, labeled on the call node, via
/// [`make_poison_type`], poisoning to `Type::Error`.
fn poison_builtin_dimension_overflow(
    diagnostics: &mut Vec<Diagnostic>,
    name: &str,
    args: &[CompiledExpr],
    span: reify_core::SourceSpan,
) -> Type {
    let arg_types = args
        .iter()
        .map(|arg| arg.result_type.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    make_poison_type(
        diagnostics,
        Diagnostic::error(format!(
            "the result dimension of `{name}({arg_types})` has an exponent out of range"
        ))
        .with_code(DiagnosticCode::DimensionExponentOverflow)
        .with_label(DiagnosticLabel::new(span, "result dimension out of range")),
    )
}

/// Return a `CompiledExpr` poison literal for **consumer-propagation** sites.
///
/// Unlike [`make_poison_literal`], this helper takes no diagnostic argument and
/// performs no `debug_assert!`.  It is for consumer sites that propagate an
/// existing `Type::Error` without emitting a new diagnostic — for example, the
/// already-poisoned short-circuit at the non-aggregation member-access arm.
///
/// Using this helper (rather than the raw `CompiledExpr::literal(Value::Undef,
/// Type::Error)`) makes producer vs. consumer sites grep-distinct.
fn propagate_poison() -> CompiledExpr {
    CompiledExpr::literal(Value::Undef, Type::Error)
}

/// The **acceptance policy** for an external `obj.member` projection: is it safe
/// to LOWER this member name to a `Value::StructureInstance` field read?
///
/// Deliberately NOT the membership authority. That is
/// [`member_path::resolve_hop`] (task #5424, contract C1-iv), which scans the
/// full five-container union `value_cells ∪ guarded_groups[].members ∪
/// sub_components ∪ ports ∪ realizations`. This predicate is narrower on
/// purpose: it accepts `value_cells ∪ ports ∪ sub_components` only.
///
/// The two containers it omits are genuine members the resolver knows about,
/// but accepting them here would lower to a projection the runtime cannot
/// materialise — `StructureInstanceData.fields` excludes them, so the read
/// silently evaluates to `Value::Undef`, exactly the pre-existing class already
/// documented for ports/subs at the `member_known` note below. Trading today's
/// loud `StructureMemberNotFound` for a silent undef is what PRD decision D9
/// forbids, so the widening waits on the constructor/eval materialization half
/// (#5935). #5430 (η) converts this site to the resolver; it may not widen
/// acceptance before #5935 lands.
///
/// Used at both the purpose-subject concrete-subject validation path (task-2200)
/// and the SIR-α entity-scope StructureRef member-access path (task-3540 /
/// ds-sentinel L4, task #4649), so the two diagnostics stay in lockstep.
fn template_has_member(template: &TopologyTemplate, name: &str) -> bool {
    template.value_cells.iter().any(|vc| vc.id.member == name)
        || template.ports.iter().any(|p| p.name == name)
        || template.sub_components.iter().any(|sc| sc.name == name)
}

/// Returns `true` if `template` declares a port named `port_name` with a
/// nested `priv param` member named `member` (task #5171). Companion to
/// [`member_path::resolve_hop`]'s `PrivateMember` verdict, but keyed by the
/// port-qualified composite name `CompiledPort::members` cells actually carry
/// (`ValueCellId.member == "<port_name>.<member>"`, set in entity.rs's
/// port-member compilation), rather than a bare top-level member name.
///
/// A separate helper is needed because the two-level `<sub>.<port>.<member>`
/// access shape never reaches the resolver: the intermediate `<sub>.<port>`
/// access does not resolve to a `Type::StructureRef` (ports are absent from
/// `value_cells`), so the `Type::StructureRef` member-access block's priv gate
/// is never entered for the outer `.<member>`. The AST-pattern branch in
/// `compile_expr_guarded` (mirroring the cluster / keyed-sub branches) calls
/// this directly instead. Retiring that shape — and with it this helper — is
/// task η's (#5430), which routes the two-level matchers through
/// `member_path::resolve_member_path`.
///
/// The `kind == Param` guard mirrors the load-bearing guard on
/// `member_path::value_cell_visibility`: a port may also declare `let` members,
/// which default to `Visibility::Private` but are never externally accessible
/// by name.
pub(crate) fn port_member_is_priv(
    template: &TopologyTemplate,
    port_name: &str,
    member: &str,
) -> bool {
    template.ports.iter().any(|p| {
        // Short-circuit on the name check first so the `format!` allocation
        // below only happens for an actually-matching port, not on every
        // port scanned.
        p.name == port_name && {
            let composite = format!("{port_name}.{member}");
            p.members.iter().any(|vc| {
                vc.id.member == composite
                    && vc.kind == ValueCellKind::Param
                    && vc.visibility == Visibility::Private
            })
        }
    })
}

/// Resolve a `<sub>.<port>.<member>` receiver ident to the name of the structure
/// that declares `<port>`, for the priv port-member gate in `compile_member_access`.
///
/// Two receiver sources, checked in order:
///   1. A sub-component of the enclosing structure — `scope.sub_component_types`
///      (the external-access receiver task #5171 handled: `h.secret.main` where
///      `h` is a `sub`).
///   2. A function-body param / local bound to a `Type::StructureRef(name)` —
///      `scope.resolve(name)` (the fn-body receiver: `fn leak(m: PortHost) -> …
///      { m.secret.main }`). Fn-body params/lets are registered into `scope.names`
///      via `scope.register`, NOT `sub_component_types`, so the sub lookup misses
///      them; this fallback lets the gate fire for the fn-body receiver too.
///
/// Returns the structure name (owned) or `None`. The caller keeps the
/// `sub_name != "self"` / `!collection_sub_names` guards and the
/// `port_member_is_priv` fire condition, so adding this receiver source cannot
/// relax the gate or mis-claim cluster / keyed-sub accesses — it only widens
/// *which receiver idents* the already-name-specific gate considers.
fn receiver_structure_name(scope: &CompilationScope, sub_name: &str) -> Option<String> {
    if let Some(name) = scope.sub_component_types.get(sub_name) {
        return Some(name.clone());
    }
    if let Some((_, Type::StructureRef(name))) = scope.resolve(sub_name) {
        return Some(name.clone());
    }
    None
}

/// The four **determinacy predicate** intrinsics — the single source of truth
/// for the `determinacy_kind` dispatch in the `NoUserFunctions` ladder below.
///
/// Unlike every other ladder family, this vocabulary has no `*_signatures.rs`
/// module and no `*_result_type` resolver: the names are transformed into
/// `DeterminacyPredicateKind` nodes inline. Promoting the list to a slice
/// (task #5371) is what lets `unresolved_function::is_known_builtin` see the
/// family at all, so a call to `determined(x)` is not reported as an
/// unresolved function.
///
/// **Maintenance contract**: adding a name here REQUIRES a parallel arm in the
/// `determinacy_kind` dispatch below AND a new `DeterminacyPredicateKind`
/// variant. The dispatch *reads* this slice as its membership gate, so a name
/// cannot enter the vocabulary without appearing here. The reverse direction
/// is covered by exhaustiveness, not a test: an entry here with no `match` arm
/// falls to `_ => None` and the predicate silently becomes an ordinary
/// function call — so treat a new entry as incomplete until its arm exists.
///
/// Case-sensitive: Reify function names are snake_case.
pub(crate) const DETERMINACY_PREDICATE_NAMES: &[&str] = &[
    "determined",
    "undetermined",
    "constrained",
    "partially_determined",
];

/// The Option/Map recovery combinators whose `dflt` argument type must unify
/// with the subject's element type (contract C-3,
/// PRD docs/prds/v0_6/result-and-fallback.md).
///
/// `is_fallback_combinator` uses this slice as its single source of truth;
/// the `DiagnosticCode::FallbackType` doc comment in `reify-core/src/diagnostics.rs`
/// references this list rather than re-enumerating members, so adding or
/// removing a combinator name requires only editing this constant.
///
/// `or_else`, `is_some`, and `is_none` are **not** in this set — they carry
/// no default-vs-element contract.
const FALLBACK_COMBINATORS: &[&str] = &["unwrap_or", "or_default", "fallback", "get_or"];

/// Returns `true` for the Option/Map recovery combinators whose default
/// argument type must unify with the subject's element type (contract C-3,
/// PRD docs/prds/v0_6/result-and-fallback.md).
///
/// These names emit `DiagnosticCode::FallbackType` (E_FALLBACK_TYPE) instead
/// of `FnTypeArgConflict` when a type-arg conflict is detected in the generic
/// call resolver.  `or_else` / `is_some` / `is_none` are excluded: they have
/// no default-vs-element contract.
///
/// **Name-shadowing note:** the dispatch is on the raw call-site name string.
/// A user-defined generic function that happens to share one of these names
/// (e.g. `pub fn unwrap_or<T>(…)`) would also receive `E_FALLBACK_TYPE` on a
/// type-arg conflict, even though it has no stdlib default-vs-element contract.
/// This is accepted: these are stdlib-reserved prelude names (see language
/// spec §8.12 reserved builtins), so shadowing is unlikely in practice.
fn is_fallback_combinator(name: &str) -> bool {
    FALLBACK_COMBINATORS.contains(&name)
}

/// §7.2 zero coercion for binary operator operands (task-4485/β): the zero
/// adopts its sibling's type.
///
/// An operand is a zero when it is a syntactic literal zero (see
/// [`type_compat::is_syntactic_zero_literal`]) or a constant expression that
/// folds to exactly zero ([`const_folds_to_zero`]), AND its compiled type is
/// dimensionless (`Type::Int` or `Type::Scalar{DIMENSIONLESS}`).  When one
/// operand is a zero, [`zero_adopting_sibling`] replaces it according to the
/// sibling's compiled type:
/// - a concrete `Type::Scalar{D}` with non-dimensionless D gives the
///   dimensioned literal `Scalar{0.0, D}`;
/// - a `Type::TypeParam` (a generic purpose subject's member such as
///   `subject.width`, or a generic param), whose kind is known only at run
///   time, gives `sibling * zero` (task 10398): whatever zero `eval_mul`
///   produces for the sibling's runtime value.  For a Scalar, Int or Real that
///   is a zero of the sibling's own kind and dimension.  For an aggregate
///   (Vector, Point, Tensor, Direction, Complex) it is a zero aggregate, so
///   `v + 0` on a Vector is `v`, and `p - 0` on a Point is `p - origin`, a
///   Vector; a comparison against one still has no verdict.  For any other
///   value (a String, Bool, Enum or structure instance, say) it is Undef, so
///   the refusal is attributed to the `*`.  The sibling subtree is evaluated
///   twice (evaluation is pure);
/// - any other type leaves the zero unchanged.
///
/// A dimensionless zero is never itself an adoptable sibling, so at most one
/// operand is rewritten.  `Type::ScalarParam` siblings are deliberately not
/// covered (owned by #7837).  The value layer is untouched: both forms are
/// compile-time rewrites.
///
/// Placed here (not `type_compat`) because it constructs `CompiledExpr` /
/// `Value::Scalar` objects — it is not a pure type predicate.  Called from
/// `compile_binop`, for a single binary operator and for each pair of a
/// chained comparison, BEFORE `infer_binop_type` so that the result type and
/// the downstream dimension guards see the rewritten operands.
fn coerce_zero_operand(
    left_ast: &reify_ast::Expr,
    left: CompiledExpr,
    right_ast: &reify_ast::Expr,
    right: CompiledExpr,
) -> (CompiledExpr, CompiledExpr) {
    fn is_dimensionless_zero(ast: &reify_ast::Expr, compiled: &CompiledExpr) -> bool {
        let dimensionless = match &compiled.result_type {
            Type::Int => true,
            Type::Scalar { dimension } => dimension.is_dimensionless(),
            _ => false,
        };
        dimensionless
            && (type_compat::is_syntactic_zero_literal(ast) || const_folds_to_zero(compiled))
    }

    if is_dimensionless_zero(left_ast, &left) {
        (zero_adopting_sibling(left, &right), right)
    } else if is_dimensionless_zero(right_ast, &right) {
        let right = zero_adopting_sibling(right, &left);
        (left, right)
    } else {
        (left, right)
    }
}

/// The operand [`coerce_zero_operand`] uses in place of `zero` when the other
/// operand is `sibling`.
fn zero_adopting_sibling(zero: CompiledExpr, sibling: &CompiledExpr) -> CompiledExpr {
    match sibling.result_type {
        Type::Scalar { dimension } if !dimension.is_dimensionless() => CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.0,
                dimension,
            },
            Type::Scalar { dimension },
        ),
        Type::TypeParam(_) => CompiledExpr::binop(
            reify_ir::BinOp::Mul,
            sibling.clone(),
            zero,
            sibling.result_type.clone(),
        ),
        _ => zero,
    }
}

/// Best-effort compile-time fold of a numeric operand to its SI magnitude.
///
/// Returns the folded value when `expr` is a constant arithmetic expression over
/// numeric literals (`Int` / `Real` / dimensioned `Scalar`), `None` otherwise.
/// Used by [`coerce_zero_operand`] to recognize operands that EVALUATE to exactly
/// zero even when not written as a syntactic `0` (e.g. `1 - 1`, or
/// `2m^2 * (5m - 5m) / 0.5m^3`).
///
/// Only the numeric MAGNITUDE is folded here; the operand's dimension is read
/// separately from its `result_type`.  This is what makes the dimensioned vs
/// dimensionless distinction work: `1m - 1m` folds to `0` but its `result_type`
/// is `Scalar[m]` (non-dimensionless), so [`coerce_zero_operand`]'s
/// `is_dimensionless` guard leaves it alone and a genuine dimension mismatch
/// (e.g. `mass > 1m - 1m`) still errors — whereas `1 - 1` (dimensionless `0`)
/// is coerced and `mass > 1 - 1` compiles clean.
///
/// Deliberately conservative: only numeric `Literal`s and `Add`/`Sub`/`Mul`/`Div`
/// / unary `Neg` over them fold.  Any value-cell reference, function call, or
/// other node yields `None` (not a compile-time constant).
fn const_numeric_value(expr: &CompiledExpr) -> Option<f64> {
    use reify_ir::{BinOp, CompiledExprKind, UnOp};
    match &expr.kind {
        CompiledExprKind::Literal(value) => match value {
            Value::Int(i) => Some(*i as f64),
            Value::Real(r) => Some(*r),
            Value::Scalar { si_value, .. } => Some(*si_value),
            _ => None,
        },
        CompiledExprKind::BinOp { op, left, right } => {
            let l = const_numeric_value(left)?;
            let r = const_numeric_value(right)?;
            match op {
                BinOp::Add => Some(l + r),
                BinOp::Sub => Some(l - r),
                BinOp::Mul => Some(l * r),
                // Guard against div-by-zero producing inf/NaN; a non-constant or
                // degenerate denominator simply makes this "not a constant zero".
                BinOp::Div if r != 0.0 => Some(l / r),
                _ => None,
            }
        }
        CompiledExprKind::UnOp { op: UnOp::Neg, operand } => {
            const_numeric_value(operand).map(|v| -v)
        }
        _ => None,
    }
}

/// Returns `true` when `expr` is a compile-time constant that folds to numeric
/// zero (see [`const_numeric_value`]).  Subsumes a bare syntactic `0`.
fn const_folds_to_zero(expr: &CompiledExpr) -> bool {
    const_numeric_value(expr) == Some(0.0)
}

/// Emit compile-time operand-kind diagnostics for comparison operators
/// (task-4490 / PRD §7.1 / `E_CmpOperandKind` / `E_CmpDimensionMismatch`).
///
/// # When to call
///
/// Call from the `compile_binop` site AFTER `infer_binop_type`, guarded by
/// `matches!(bin_op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)`.
/// Also called per-pair in the chained-comparison path (step-8).
///
/// # What it checks
///
/// 1. **Gradualism**: if either operand is `Type::Error` (poison) or
///    `Type::TypeParam(_)` (unresolved auto/generic), return immediately.
///    Emitting a secondary diagnostic on a poisoned or not-yet-resolved operand
///    would produce cascade noise — the underlying error is the root cause.
///
/// 2. **Per-operand kind check**: for each operand that is not already the
///    correct kind for this operator family, push a `DiagnosticCode::CmpOperandKind`
///    error:
///    - ORDER ops (`<`, `<=`, `>`, `>=`): acceptable = `is_orderable_scalar`
///      (Int | Scalar).
///    - EQUALITY ops (`==`, `!=`): acceptable = `is_equatable_kind`
///      (Bool | Int | String | Scalar | Enum).
///      For Tensor/Matrix operands, append a fixit ("reduce to a scalar first, e.g.
///      `eigenvalues(x)[0]` or `trace(x)`") to the message AND populate
///      `with_candidates(["eigenvalues(x)[0]", "trace(x)"])` for machine-readable
///      IDE quick-fix support.
///
/// 3. **Dimension check** (step-6): added in a follow-up; not yet implemented here.
///
/// # Result type
///
/// Result type is NOT poisoned — comparison ops return `Type::Bool` even when
/// operands are wrong.  Mirrors the And/Or/Implies guard (`LogicalOperandNotBool`).
fn emit_comparison_operand_diagnostics(
    bin_op: reify_ir::BinOp,
    op_str: &str,
    left_ty: &Type,
    right_ty: &Type,
    span: reify_core::SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) {
    use reify_ir::BinOp;
    use type_compat::{format_dimension_mismatch_diagnostic, is_equatable_kind, is_orderable_scalar};

    // Gradualism: Error (poison) or TypeParam (unresolved) → no secondary diagnostic.
    // Emitting a secondary kind error on a poisoned or not-yet-resolved operand would
    // produce cascade noise — the underlying error is the root cause.
    //
    // NOTE: the dimension-parametric scalar `Scalar<Q>` (Type::ScalarParam, from
    // dimension-kinded generic fns like std.fields::threshold) is deliberately NOT
    // skipped here — it is a genuine, well-formed comparable scalar, so
    // is_orderable_scalar/is_equatable_kind accept it directly. Accepting in the
    // predicate (rather than early-returning) still lets a bad *sibling* operand —
    // e.g. `Tensor > Scalar<Q>` — be flagged.
    if matches!(left_ty, Type::Error | Type::TypeParam(_))
        || matches!(right_ty, Type::Error | Type::TypeParam(_))
    {
        return;
    }

    // NOTE (task #4629, W3): the Field/StructureRef deferral that lived here
    // through task 4490 has been removed.  The original deferral comment read:
    //   "differential_field_ops.ri does max(field) < 1.0 and multi_load_bracket.ri
    //   does max(envelope_von_mises(results)) < yield — max is kind-preserving at
    //   compile time (reduces only at EVAL), so flagging these would be a false
    //   positive."
    // That root cause is now fixed: task #4629 W1 special-cases min/max in
    // math_fn_result_type to return the reduced codomain scalar (not the Field) when
    // the first arg is Type::Field, and W2 wires a name-only fea-envelope resolver
    // so envelope_von_mises/envelope_max_principal/envelope_displacement_magnitude
    // type as Field<Point3<Length>,Scalar<Pressure/Length>> rather than StructureRef.
    // After these fixes `max(field)` and `max(envelope_von_mises(results))` both type
    // as scalars at compile time, so is_orderable_scalar adjudicates them correctly
    // without the blanket deferral.  A whole Field<D,C> or StructureRef is neither
    // orderable nor equatable → CmpOperandKind; reductions to scalars are accepted.

    let is_order_op = matches!(bin_op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge);

    // Check left operand kind.
    let left_acceptable = if is_order_op {
        is_orderable_scalar(left_ty)
    } else {
        is_equatable_kind(left_ty)
    };
    if !left_acceptable {
        diagnostics.push(make_cmp_kind_diagnostic(op_str, "left", left_ty, span));
    }

    // Check right operand kind.
    let right_acceptable = if is_order_op {
        is_orderable_scalar(right_ty)
    } else {
        is_equatable_kind(right_ty)
    };
    if !right_acceptable {
        diagnostics.push(make_cmp_kind_diagnostic(op_str, "right", right_ty, span));
    }

    // Dimension-mismatch arm — only runs when NEITHER operand produced a kind error.
    // Mirrors the Add/Sub guard at expr.rs ~1324-1364 (PRD §11 Q1: reuse DimensionMismatch).
    if left_acceptable && right_acceptable {
        match (left_ty, right_ty) {
            // Both scalar-kind, different dimensions (e.g. `Length < Mass` or
            // `efficiency > 5mm`).
            //
            // NOTE (task #4629, W5): the former `!ld.is_dimensionless() &&
            // !rd.is_dimensionless()` suppression has been REMOVED.  The original
            // rationale was that generic `purpose P(subject : Structure)` member
            // accesses like `subject.width` returned `Real` (dimensionless fallback),
            // so `subject.width > 0mm` would have been a false-positive `Real vs
            // Scalar[m]` mismatch.  W5 fixes the root cause instead: WILDCARD
            // "Structure" member accesses now return `Type::TypeParam("StructureMember")`
            // (see the B2 site above), which triggers the TypeParam gradualism
            // early-return (lines 353-357) and silences the generic-body case
            // without a coarse dimensionless blanket.
            //
            // Consequence: genuine dimensionless-vs-dimensioned bugs like
            // `efficiency > 5mm` (Real vs Scalar[Length]) now correctly error.
            (Type::Scalar { dimension: ld }, Type::Scalar { dimension: rd })
                if ld != rd =>
            {
                diagnostics.push(format_dimension_mismatch_diagnostic(
                    "comparison",
                    left_ty,
                    right_ty,
                    span,
                ));
            }
            // Dimensioned Scalar vs non-dimensionless Int (e.g. mass > 5).
            // The β zero-coercion (coerce_zero_operand) already rewrites literal `0` to
            // match the sibling's dimension, so `mass > 0` never reaches this arm.
            (Type::Scalar { dimension }, Type::Int)
            | (Type::Int, Type::Scalar { dimension })
                if !dimension.is_dimensionless() =>
            {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "incompatible types in comparison: {} vs {}",
                        left_ty, right_ty,
                    ))
                    .with_label(DiagnosticLabel::new(span, "dimensioned vs dimensionless")),
                );
            }
            _ => {}
        }
    }
}

/// Build a `DiagnosticCode::CmpOperandKind` diagnostic for one offending operand.
///
/// For Tensor/Matrix operands the message includes the eigenvalues/trace fixit
/// and the candidates list is populated for machine-readable IDE quick-fix support.
fn make_cmp_kind_diagnostic(
    op_str: &str,
    side: &str,
    ty: &Type,
    span: reify_core::SourceSpan,
) -> Diagnostic {
    let is_reducible = matches!(ty, Type::Tensor { .. } | Type::Matrix { .. });
    let (msg, candidates): (String, Vec<&str>) = if is_reducible {
        (
            format!(
                "comparison `{op_str}` {side} operand is not a comparable kind, got `{ty}`; \
                 reduce to a scalar first, e.g. `eigenvalues(x)[0]` or `trace(x)`"
            ),
            vec!["eigenvalues(x)[0]", "trace(x)"],
        )
    } else {
        let hint = if matches!(ty, Type::Int | Type::Scalar { .. }) {
            // orderable-scalar is not the issue — should not reach here
            String::new()
        } else {
            String::new()
        };
        (
            format!(
                "comparison `{op_str}` {side} operand must be a comparable kind, got `{ty}`{hint}"
            ),
            vec![],
        )
    };

    let mut d = Diagnostic::error(msg)
        .with_code(DiagnosticCode::CmpOperandKind)
        .with_label(DiagnosticLabel::new(span, "not a comparable kind"));
    if !candidates.is_empty() {
        d = d.with_candidates(candidates.iter().map(|s| s.to_string()));
    }
    d
}

/// Scan raw AST `args` for the first `ExprKind::Auto` and emit an
/// `E_AUTO_NOT_AT_BINDING_SITE` gate diagnostic if one is found.
///
/// Returns `Some(poison)` so the caller can `return` immediately on a match,
/// short-circuiting all downstream compilation of the poisoned subtree and
/// guaranteeing exactly ONE diagnostic (anti-cascade, task-448/1912/1921).
/// Returns `None` when no `auto` arg is present.
///
/// The `position` closure is called lazily — only when an `auto` arg is
/// actually found — so callers pay zero allocation cost on the common
/// (no-auto) path. Each site passes `|| format!(...)` with a descriptor that
/// names the offending operand position (e.g. `"a function-call argument
/// (function 'clamp')"` or `"a trait-static-call argument
/// (Defaultable::make_default)"`).
/// Only the first offending arg is reported (`.find()`, not `.filter()`) — the
/// first-arg-only anti-cascade contract is locked in by
/// `function_call_multi_auto_reports_only_first_arg`.
///
/// The label text `"auto not allowed at this operand position"` is intentionally
/// generic across all three sites: the primary message already embeds the
/// site-specific `position` descriptor, so the label serves only as a span
/// anchor and does not need to repeat that detail.
fn reject_auto_in_arg_list(
    args: &[reify_ast::Expr],
    position: impl FnOnce() -> String,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<CompiledExpr> {
    args.iter().find(|a| matches!(a.kind, reify_ast::ExprKind::Auto { .. })).map(|auto_arg| {
        make_poison_literal(
            diagnostics,
            Diagnostic::error(format!(
                "auto is not allowed in {}; to expose a free parameter, \
                 declare `param <name> = auto` at a binding site instead",
                position(),
            ))
            .with_code(DiagnosticCode::AutoNotAtBindingSite)
            .with_label(DiagnosticLabel::new(
                auto_arg.span,
                "auto not allowed at this operand position",
            )),
        )
    })
}

/// Emit the cross-sub geometry-access diagnostic via `make_poison_literal` (task-3397).
///
/// Used at all three sub-member-access sites (non-collection sub, bare collection
/// sub, indexed collection sub) when the missing member is found in
/// `scope.sub_realization_names` — i.e. it exists as a `RealizationDecl` on the
/// child template, but cross-sub geometry access is not yet supported in v0.1.
///
/// Centralising the wording here prevents drift across the three call sites and
/// makes the keyword "geometry"+"not yet supported in v0.1" grep-findable in one
/// place.  The anti-cascade contract is preserved: `make_poison_literal` returns
/// `Type::Error`, so downstream type-checks short-circuit and no cascade
/// diagnostics fire.
#[track_caller]
fn make_cross_sub_geometry_error(
    diagnostics: &mut Vec<Diagnostic>,
    member: &str,
    sub_name: &str,
    child_struct: &str,
    span: reify_core::SourceSpan,
) -> CompiledExpr {
    make_poison_literal(
        diagnostics,
        Diagnostic::error(format!(
            "cross-sub access to geometry-typed member '{}' on sub '{}' \
             is not yet supported in v0.1; compose geometry inside '{}' \
             or pass scalar parameters to its primitives",
            member, sub_name, child_struct
        ))
        .with_label(DiagnosticLabel::new(span, "cross-sub geometry access")),
    )
}

/// Check whether `member` is a geometry realization on the sub named `sub_name`,
/// and if so emit the cross-sub geometry diagnostic via `make_cross_sub_geometry_error`
/// (task-3397).
///
/// Returns `Some(poisoned_expr)` when the member is found in
/// `scope.sub_realization_names[sub_name]`, so the caller can `return` early with
/// `Type::Error` and skip the generic "unknown member" path.  Returns `None` when
/// the member is not a realization, allowing the caller to fall through to its
/// existing generic-error branch.
///
/// Used at the two **collection-sub** member-access sites (bare collection sub,
/// indexed collection sub).  Collection-sub cross-sub geometry remains deferred
/// in v0.1 because per-instance handles would require per-element realisation,
/// which is out of scope.  The **non-collection** sub site uses the sibling
/// helper [`try_resolve_cross_sub_geometry_value_ref`] instead, which produces a
/// working value-ref (task 3441) rather than a diagnostic.
///
/// # Invariant (task-3420)
///
/// `sub_realization_names[sub_name].is_some()` implies
/// `sub_component_types.contains_key(sub_name)`.  Both maps are populated
/// together in `entity.rs` (regular Sub pre-pass and match-arm Sub pre-pass)
/// inside the same `if let Some(child_tmpl) = find_template(...)` guard, with
/// `sub_component_types` written unconditionally before the template lookup.
/// The `sub_component_types.get(sub_name)` lookup below enforces this invariant
/// in **all** build modes (debug and release; task-3431) and names the offending
/// sub instance in the panic message (task-3439), so a future code path that
/// populates `sub_realization_names` without `sub_component_types` panics
/// loudly rather than silently producing a diagnostic that names the sub
/// instance instead of its child structure.
pub(crate) fn try_emit_cross_sub_geometry(
    scope: &CompilationScope<'_>,
    sub_name: &str,
    member: &str,
    span: reify_core::SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<CompiledExpr> {
    if scope
        .sub_realization_names
        .get(sub_name)
        .is_some_and(|s| s.contains(member))
    {
        let child_struct = scope
            .sub_component_types
            .get(sub_name)
            .unwrap_or_else(|| panic!(
                "sub_realization_names ⊂ sub_component_types invariant (task-3420; release-enforced task-3431): \
                 sub '{}' has realization entries but no structure-name entry — check entity.rs Sub/match-arm pre-passes",
                sub_name
            ))
            .as_str();
        Some(make_cross_sub_geometry_error(
            diagnostics,
            member,
            sub_name,
            child_struct,
            span,
        ))
    } else {
        None
    }
}

/// **Non-collection** sub working path for cross-sub geometry access (task 3441).
///
/// When `<sub_name>` is a non-collection sub of the current entity AND `<member>`
/// is a geometry realisation on its child structure (per
/// `scope.sub_realization_names[sub_name].contains(member)`), this helper
/// produces a synthetic `CompiledExpr` of kind
/// `CompiledExprKind::CrossSubGeometryRef` (task 3508) whose entity stamp follows
/// the same `format!("{}.{}", entity_name, sub_name)` convention used at
/// expr.rs:1317 for scalar cross-sub member access, with `Type::Geometry`.
///
/// Returns `None` when the member is neither a geometry realisation nor a
/// forward-declared member, allowing the caller to fall through to its existing
/// "unknown member" branch.
///
/// **No diagnostic emitted on success.**  After GHR-γ step-4 the
/// `CrossSubGeometryRef` falls through to the standard `ValueCellDecl` path in
/// entity.rs.  The eval side (engine_build.rs `seed_cross_sub_named_steps`)
/// stamps the scoped value cell (`ValueCellId("<parent>.<sub>", member)`) with a
/// `Value::GeometryHandle` derived from the child's realization handle.  The
/// eval-time arm in `reify_expr::eval_expr` dereferences the scoped cell
/// directly (GHR-γ step-8).
///
/// The collection-sub call sites continue to use [`try_emit_cross_sub_geometry`]
/// to emit the v0.1 diagnostic until per-instance handles are implemented.
///
/// # Forward-declared sub (scalar fallback, task 3806 step-10)
///
/// When the parent template is compiled before the child template (i.e., the sub's
/// `structure_name` was not yet in `compiled_templates` at the time the parent's
/// scope was built), `scope.sub_member_types` and `scope.sub_realization_names`
/// are both empty for that sub.
///
/// The two cases are handled differently to avoid a panic in eval:
///
/// * **Genuine geometry realization** (`sub_realization_names[sub].contains(member)`):
///   emit `CrossSubGeometryRef` — the bare-let drop site in entity.rs silently drops
///   it.  `CrossSubGeometryRef` must only appear at bare-let top-level (hence the
///   `unreachable!()` guard in `eval_expr`).
///
/// * **Forward-declared child, non-geometry member**: emit `ValueCellRef(scoped_id,
///   Type::Geometry)` instead.  `CrossSubGeometryRef` would panic in `eval_expr` when
///   it appears inside a constraint BinOp (not at bare-let top-level), so we use
///   `ValueCellRef` — which the solver evaluates by snapshot lookup, not by panicking.
///   The deferred post-pass (`phase_sub_override_autos`) pushes the scoped Auto
///   `ValueCellDecl` into the parent template once all entities are compiled, and
///   the M3 solver resolves it against the parent's constraints.
///
/// Note: `geometry_operand.rs::try_resolve_cross_sub_geom_ref` still uses the combined
/// `sub_member_is_cross_sub_geometry_or_forward_declared` predicate for GeomRef::Sub
/// resolution; only the value-ref path (this function) distinguishes the two cases.
fn try_resolve_cross_sub_geometry_value_ref(
    scope: &CompilationScope<'_>,
    sub_name: &str,
    member: &str,
) -> Option<CompiledExpr> {
    // Split the two reasons a member might be absent from sub_member_types:
    //   1. Genuine geometry realization — sub_realization_names contains the member.
    //   2. Forward-declared child — sub_component_types has the sub but
    //      sub_member_types does not (child not yet compiled).
    let has_realization = scope
        .sub_realization_names
        .get(sub_name)
        .is_some_and(|s| s.contains(member));
    let is_forward_declared = scope.sub_component_types.contains_key(sub_name)
        && !scope.sub_member_types.contains_key(sub_name);

    if !has_realization && !is_forward_declared {
        return None;
    }

    let scoped_entity = format!("{}.{}", scope.entity_name, sub_name);
    let scoped_id = ValueCellId::new(&scoped_entity, member);

    if has_realization {
        // Genuine geometry member: emit the typed CrossSubGeometryRef discriminator
        // so the bare-let drop site in entity.rs can recognise and silently drop it
        // (V0.1 no-op with a warning).  Safe only at bare-let top-level; the
        // `unreachable!()` in eval_expr guards this invariant.
        Some(CompiledExpr::cross_sub_geometry_ref(scoped_id, Type::Geometry))
    } else {
        // Forward-declared child (is_forward_declared, !has_realization):
        // emit ValueCellRef so constraint expressions can be evaluated by the
        // solver without panicking.  The static type is `Type::Error` — the child
        // is not yet compiled, so the member's true type is genuinely unknown here.
        //
        // `Type::Error` (rather than the former `Type::Geometry` placeholder) is
        // load-bearing for the type-hygiene comparison guard (task 4490): it
        // propagates through arithmetic via `infer_binop_type`'s anti-cascade
        // (`2 * Error → Error`) and is skipped by the guard's gradualism.  The old
        // `Type::Geometry` placeholder instead yielded `Int` under `*`, so a
        // forward-declared dimensional constraint like `2 * self.b.bore == 20mm`
        // typed as `Int == Scalar[m]` and the guard false-positived.
        //
        // Eval is unaffected: the DimensionalSolver evaluates constraint operands
        // numerically via `reify_expr::eval_expr(...).as_f64()` and never inspects
        // an operand's static `Type`, so it produces identical residuals regardless
        // of declaration order.  Regression guard:
        // `reify_eval/tests/auto_sub_override_resolution.rs`
        //   `sub_override_auto_forward_declared_dimensional_constraint_type_agnostic`
        // (task 4123 step-1; placeholder type changed Geometry→Error for task 4490).
        Some(CompiledExpr::value_ref(scoped_id, Type::Error))
    }
}

/// Resolve `<scope>.<cluster>.<inner>` against a per-arm member-type map for a
/// match-arm decl group (task 2373).
///
/// Shared by the `self.<cluster>.<inner>` and `<sub>.<cluster>.<inner>`
/// branches in the `MemberAccess` arm of `compile_expr_guarded`. The two
/// call sites differ only in:
///
/// * `scoped_entity` — the entity stamp for the synthetic `ValueCellId`
///   (`scope.entity_name` for the inner case, `<entity>.<sub>` for the
///   external case),
/// * `sub_qualifier` — diagnostic preamble fragment (`None` ⇒ "match-arm
///   types"; `Some("bolt")` ⇒ "match-arm types of sub 'bolt'"),
///
/// while the per-arm lookup, missing-arm filter, divergent-types branch,
/// and synthetic stamp construction are identical. Extracting them here
/// avoids the ~70 lines of duplication called out in the post-impl review.
///
/// Returns a poison literal (`Type::Error`) on missing-arm or divergent-type
/// diagnostics so downstream expressions don't cascade.
///
/// # Empty `per_arm` invariant (review-cycle-1, blocking-fix; task 2373 step-22)
///
/// Empty `per_arm` is a producer-side bug. This guard is the single source of
/// truth for the empty-per_arm "match-arm cluster has no resolvable arm
/// structures" diagnostic for **both** call sites:
///
/// * `self.<cluster>.<inner>` (inner call site, expr.rs ~1029) — task 2869
///   removed the former `Some(arms) if !arms.is_empty()` precheck there and
///   now passes `.map(Vec::as_slice).unwrap_or(&[])` directly, so `None` and
///   `Some(empty)` both reach this guard.
/// * `<sub>.<cluster>.<inner>` (external call site, expr.rs ~1188) — checked
///   that the cluster entry exists before calling, but per_arm can still be
///   empty if no arm structures resolved.
///
/// Centralizing here means any future call site is safe by construction and
/// emits a uniform diagnostic without a separate precheck.
fn resolve_cluster_inner_member(
    per_arm: &[(String, std::collections::BTreeMap<String, Type>)],
    inner: &str,
    scoped_entity: &str,
    group_name: &str,
    sub_qualifier: Option<&str>,
    span: SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    // Empty per_arm guard (task 2373 step-22): without this, the
    // `missing.is_empty()` branch below would index `lookups[0]` and panic
    // with index-out-of-bounds. Emit a uniform cluster-shape diagnostic and
    // return a poison literal so downstream expressions don't cascade.
    if per_arm.is_empty() {
        let qualifier_pre = match sub_qualifier {
            Some(s) => format!(" of sub '{}'", s),
            None => String::new(),
        };
        return make_poison_literal(
            diagnostics,
            Diagnostic::error(format!(
                "match-arm cluster '{}'{} has no resolvable arm structures; \
                 cannot resolve member '{}'",
                group_name, qualifier_pre, inner
            ))
            .with_label(DiagnosticLabel::new(
                span,
                "cluster has no resolved arm structures",
            )),
        );
    }
    let lookups: Vec<(String, Option<Type>)> = per_arm
        .iter()
        .map(|(sname, mts)| (sname.clone(), mts.get(inner).cloned()))
        .collect();
    let missing: Vec<&str> = lookups
        .iter()
        .filter_map(|(s, t)| if t.is_none() { Some(s.as_str()) } else { None })
        .collect();

    let qualifier: String = match sub_qualifier {
        Some(s) => format!(" of sub '{}'", s),
        None => String::new(),
    };

    if missing.is_empty() {
        // All arms have the field; check that all types agree.
        let first_type = lookups[0].1.clone().unwrap();
        let all_equal = lookups.iter().all(|(_, t)| t.as_ref() == Some(&first_type));
        if all_equal {
            let synthetic_member = format!("__match_arm_group_{}__{}", group_name, inner);
            let id = ValueCellId::new(scoped_entity, &synthetic_member);
            return CompiledExpr::value_ref(id, first_type);
        }
        // Divergent types across arms — emit precise diagnostic listing each
        // arm's structure → divergent type.
        let divergent: Vec<String> = lookups
            .iter()
            .map(|(s, t)| {
                format!(
                    "{}: {}",
                    s,
                    t.as_ref().map(|x| x.to_string()).unwrap_or_default()
                )
            })
            .collect();
        return make_poison_literal(
            diagnostics,
            Diagnostic::error(format!(
                "field '{}' has divergent types across match-arm types{}: {}",
                inner,
                qualifier,
                divergent.join(", ")
            ))
            .with_label(DiagnosticLabel::new(
                span,
                "divergent field types across cluster arms",
            )),
        );
    }
    // Some arms are missing the field — emit precise diagnostic naming the
    // offending arm types.
    make_poison_literal(
        diagnostics,
        Diagnostic::error(format!(
            "field '{}' is not present in match-arm types{}: {}",
            inner,
            qualifier,
            missing.join(", ")
        ))
        .with_label(DiagnosticLabel::new(
            span,
            "field missing from one or more cluster arms",
        )),
    )
}

/// Aggregation operations available on collection subs.
///
/// When accessed through `self.<sub>.<member>`, these emit a "drop self." recommendation
/// rather than the indexed-access recommendation used for regular struct members.
/// Also used by the general method-call path to infer result types for collection methods.
const COLLECTION_AGGREGATION_MEMBERS: &[&str] = &["count", "sum", "keys", "values"];

/// Reflective aggregation member names for purpose subjects.
///
/// When a purpose body accesses `subject.<name>` where `subject` has type
/// `StructureRef(_)` and `<name>` is in this list, the compiler emits an empty
/// `ListLiteral` with `result_type = Type::List(Box::new(Type::dimensionless_scalar()))`.
///
/// Semantics:
/// - Compile-time only: runtime expansion of the list elements against the bound
///   entity's actual params is deferred to a follow-up task.
/// - The empty list means `forall p in subject.params: ...` evaluates vacuously
///   true at eval time, which is safe and anti-cascade-consistent.
/// - `Type::dimensionless_scalar()` element type is future-proof; a later task can refine to
///   `List<ParamRef>` without changing call-site patterns.
///
/// Deferred names (documented in `crates/reify-mcp/src/tools/chunks/purposes.md`
/// but not yet exercised by `examples/m5_purpose.ri`): `sub_entities`, `ports`,
/// `constraints`. Add them here and to the activation-time expansion when ready.
const PURPOSE_REFLECTIVE_AGGREGATION_MEMBERS: &[&str] =
    &["params", "geometric_params", "material_params"];

/// Structural-query accessor names on `self` in entity scope.
///
/// When a structure body accesses `self.<name>` where `<name>` is in this list
/// and no user-declared param/let/sub with that name exists, the compiler emits a
/// `CompiledExprKind::MethodCall` node with result type
/// `Type::List(Box::new(Type::StructureRef(WILDCARD_STRUCTURE_KIND)))`.
///
/// Semantics:
/// - `self.children` — direct sub-entity instances (one level deep).
/// - `self.members`  — all members (params + sub-entities) at this level.
/// - `self.descendants` — all sub-entity instances transitively.
///
/// User-declared params/lets/subs shadow these names because the dispatch is
/// placed in the `None` arm of `scope.resolve(member)`, i.e. only when no
/// user-definition matches.
///
/// Runtime enumeration (actually populating the list) is deferred to the β/γ
/// tasks; this α task provides compiler-typing only.
const STRUCTURAL_QUERY_ACCESSORS: &[&str] = &crate::source_unit_tables::StructuralQuery::NAMES;

/// Entity-kind name that acts as the purpose-subject wildcard.
///
/// A purpose declared as `purpose check(subject : Structure)` binds to *any*
/// structure entity at activation time — there is no static template to validate
/// member accesses against.  The compiler uses this constant to detect that case
/// and skip member validation.
///
/// If a sibling wildcard kind is ever added (e.g., `"Occurrence"` gains first-class
/// wildcard status), add it here alongside this constant rather than embedding
/// another bare string literal at the call site.
///
/// `pub(crate)` so `member_path::resolve_hop` — the single member-shape
/// authority (task 5424) — applies the same wildcard skip rather than
/// re-embedding the bare `"Structure"` literal.
pub(crate) const WILDCARD_STRUCTURE_KIND: &str = "Structure";

/// Extract the `free` flag from an `ExprKind::Auto` expression.
///
/// Returns `Some(free)` if the expression is `Auto { free }`, `None` for any other kind.
/// Used to detect auto-solved parameters and build `ValueCellKind::Auto` declarations.
pub(crate) fn extract_auto_free(expr: &reify_ast::Expr) -> Option<bool> {
    if let reify_ast::ExprKind::Auto { free, .. } = &expr.kind {
        Some(*free)
    } else {
        None
    }
}

/// Map a determinacy-intrinsic name to its reflective member name.
///
/// Returns the `PurposeReflectiveAggregation` member name for the two
/// compiler-sugar intrinsics (task-4197 α):
///
/// - `"AllParamsDetermined"`   → `Some("params")`
/// - `"AllGeometryDetermined"` → `Some("geometric_params")`
/// - anything else             → `None`
///
/// This is the **single source of truth** for the intrinsic→member mapping.
/// It is consulted by:
/// 1. `traits.rs::desugar_determinacy_intrinsic` — valid desugar in purpose bodies.
/// 2. `expr.rs::compile_expr_guarded` FunctionCall arm — scope guard that fires
///    for any intrinsic call that reaches `compile_expr` without desugaring.
pub(crate) fn determinacy_intrinsic_member(name: &str) -> Option<&'static str> {
    match name {
        "AllParamsDetermined" => Some("params"),
        "AllGeometryDetermined" => Some("geometric_params"),
        _ => None,
    }
}

pub fn compile_expr(
    expr: &reify_ast::Expr,
    scope: &CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    let mut lambda_counter = 0u32;
    compile_expr_guarded(
        expr,
        scope,
        enum_defs,
        functions,
        diagnostics,
        None,
        &mut lambda_counter,
    )
}

/// Compile an `Expr` with an optional expected-type hint, no guard.
///
/// Mirrors `compile_expr` (guard=None, fresh lambda_counter) but threads
/// `expected_type` through to `compile_expr_guarded_with_expected`.
/// Used by β (let-binding pushdown) and δ (argument-position pushdown) to
/// forward a resolved annotation or call-argument type to the collection-literal
/// arms without touching the ~10 other `compile_expr` call sites.
pub(crate) fn compile_expr_with_expected(
    expr: &reify_ast::Expr,
    scope: &CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    diagnostics: &mut Vec<Diagnostic>,
    expected_type: Option<&Type>,
) -> CompiledExpr {
    let mut lambda_counter = 0u32;
    compile_expr_guarded_with_expected(
        expr,
        scope,
        enum_defs,
        functions,
        diagnostics,
        None,
        &mut lambda_counter,
        expected_type,
    )
}

/// Resolve a collection sub name to its `List<T>` value cell.
///
/// Shared by both the bare-ident arm (`bolts`) and the `self.member` arm (`self.bolts`)
/// of the Identifier/MemberAccess branches in `compile_expr_guarded`, ensuring that
/// `self.bolts` and `bolts` compile to identical `ValueRef`s.
///
/// Resolution strategy:
/// 1. Look up `sub_name` in `scope.sub_member_types` (populated from compiled structure templates).
/// 2. Pick the lexicographically-first key in the inner `BTreeMap` (deterministic order).
/// 3. Return `ValueCellId(entity, "__list_{sub}__{first_member}")` with `Type::List(member_ty)`.
///
/// Fallback (no entry or empty inner map): returns `__list_{sub}` with
/// `List(StructureRef(type_name))`.  The structure type name (e.g. `"Bolt"`) is
/// looked up from `scope.sub_component_types` (populated unconditionally for every
/// sub declaration in the `MemberDecl::Sub` arm of `compile_entity_members` in entity.rs).
/// If absent (e.g. manually constructed scopes in unit tests), the field name is used as
/// a safety fallback.
/// This path is legitimately reached when the sub's structure template has not yet
/// been compiled (e.g. ad-hoc structures or forward references), so it must not panic.
fn resolve_collection_sub_to_list(scope: &CompilationScope, sub_name: &str) -> CompiledExpr {
    if let Some(members) = scope.sub_member_types.get(sub_name) {
        // sub_member_types inner map is BTreeMap — iteration order is lexicographic.
        if let Some((first_member, member_ty)) = members.iter().next() {
            let list_id = ValueCellId::new(
                &scope.entity_name,
                format!("__list_{}__{}", sub_name, first_member),
            );
            let list_type = Type::List(Box::new(member_ty.clone()));
            return CompiledExpr::value_ref(list_id, list_type);
        }
    }
    // Fallback: sub_member_types has no entry for this sub (structure not yet compiled,
    // ad-hoc structure, or empty params).  Use the structure type name from
    // sub_component_types so the StructureRef carries the correct type name, not the
    // field name.  Fall back to field name only if the map has no entry (safety net for
    // manually-constructed CompilationScope in unit tests).
    let type_name = scope
        .sub_component_types
        .get(sub_name)
        .cloned()
        .unwrap_or_else(|| sub_name.to_owned());
    let list_id = ValueCellId::new(&scope.entity_name, format!("__list_{}", sub_name));
    let list_type = Type::List(Box::new(Type::StructureRef(type_name)));
    CompiledExpr::value_ref(list_id, list_type)
}

/// Resolve a single-instance (non-collection) sub reference to a `StructureRef` value.
///
/// This is the **shared sub-resolution helper** for single-instance subs, called from
/// BOTH the bare-`ExprKind::Ident` fallback and the `self.<sub>` `MemberAccess` arm of
/// `compile_expr_guarded`, guaranteeing that `self.bolt` and bare `bolt` compile to
/// identical `CompiledExpr`s by construction — the same guarantee that
/// `resolve_collection_sub_to_list` provides for collection subs (`self.bolts` ≡ `bolts`).
///
/// Precondition: `sub_name` is present in `scope.sub_component_types` and absent from
/// `scope.collection_sub_names` (both conditions are checked at every call site).
fn resolve_non_collection_sub_to_structure_ref(
    scope: &CompilationScope,
    sub_name: &str,
) -> CompiledExpr {
    let structure_name = scope.sub_component_types[sub_name].clone();
    let scoped_entity = format!("{}.{}", scope.entity_name, sub_name);
    let sub_id = ValueCellId::new(&scoped_entity, "__self");
    CompiledExpr::value_ref(sub_id, Type::StructureRef(structure_name))
}

/// Build the canonical namespaced symbol for a trait-static function.
///
/// This is the **sole source of truth** for the `"Trait::method"` mangling used
/// by BOTH the producer (static-fn registration in `traits_phase`) and the
/// consumer (the `TraitStaticCall` dispatch arm in `compile_expr_guarded`).
/// Keeping it in one place means the two sides can never drift.
///
/// `::` is collision-safe: the Reify grammar forbids `::` in a user-declared
/// free-function name, so a namespaced symbol can never clash with a real fn.
pub(crate) fn trait_static_fn_symbol(trait_name: &str, method: &str) -> String {
    format!("{trait_name}::{method}")
}

/// Build the canonical per-conformer mangled symbol for a trait **instance**
/// associated function (task 3941 ζ).
///
/// This is the **sole source of truth** for the instance-assoc-fn symbol used by
/// BOTH the consumer (the `TraitMethodCall` dispatch arm in
/// `compile_expr_guarded`, which lowers `obj.(Trait::method)(…)` to a
/// `UserFunctionCall` of this symbol) and the producer (the post-entity
/// registration pass, which renames each conformer's resolved `CompiledFunction`
/// to this symbol before pushing it into the module function table). Keeping the
/// mangling in one place means the two sides can never drift (name-drift guard).
///
/// The symbol is **per-conformer** — keyed by the receiver's static structure
/// type `S` — so override-beats-default is automatic (δ already placed the
/// override-or-default `CompiledFunction` in `S`'s assoc-fn table), and the
/// three-segment form cannot collide with the static-fn namespace
/// (`Trait::method`) nor with a user free function (the Reify grammar forbids
/// `::` in a free-function name).
pub(crate) fn instance_assoc_fn_symbol(conformer: &str, trait_name: &str, method: &str) -> String {
    format!("{conformer}::{trait_name}::{method}")
}

/// Build a `CompiledExpr` for a `UserFunctionCall` node.
///
/// Centralises the `TAG_USER_FUNCTION_CALL` ContentHash fold so both the
/// `OverloadResolution::Resolved` arm and the default-padding branch produce
/// identical construction logic.  Deprecation-warning emission stays at each
/// call site: the annotation source differs between the two branches and the
/// helper has no business taking a diagnostics sink.
fn build_user_function_call_expr(
    name: &str,
    args: Vec<CompiledExpr>,
    return_type: Type,
) -> CompiledExpr {
    let content_hash = {
        let mut h = ContentHash::of(&[TAG_USER_FUNCTION_CALL]).combine(ContentHash::of_str(name));
        for arg in &args {
            h = h.combine(arg.content_hash);
        }
        h
    };
    CompiledExpr {
        kind: CompiledExprKind::UserFunctionCall {
            function_name: name.to_string(),
            args,
        },
        result_type: return_type,
        content_hash,
    }
}

/// [`instantiate_return_type`] for a `CompiledFunction` callee.
fn instantiate_call_return_type(
    callee: &CompiledFunction,
    call_name: &str,
    arg_types: &[Type],
    call_span: SourceSpan,
) -> Result<Type, Diagnostic> {
    instantiate_return_type(
        !callee.type_params.is_empty(),
        callee.params.iter().map(|(_, t)| t),
        &callee.return_type,
        call_name,
        arg_types,
        call_span,
    )
}

/// The type a call yields once unification over `arg_types` binds its type
/// parameters (task 4231 β); a non-generic callee keeps its `declared_return`
/// (INV-6/D10). `arg_types` may be a strict prefix of `declared_params` (a
/// default-padded call): trailing defaulted slots bind nothing, since a slot
/// carrying a type parameter has no valid default (`FnParamDefaultTypeMismatch`
/// at the definition). `Err` is the diagnostic to poison the call with: a
/// double-binding (`E_FALLBACK_TYPE` for the recovery combinators, contract C-3
/// in `docs/prds/v0_6/result-and-fallback.md`; else `E_FN_TYPE_ARG_CONFLICT`) or
/// a BARE unbound type-/dimension-param result. A NESTED unbound param such as
/// `Field<D, Real>` is tolerated: an enclosing call pins it (B5).
fn instantiate_return_type<'p>(
    is_generic: bool,
    declared_params: impl IntoIterator<Item = &'p Type>,
    declared_return: &Type,
    call_name: &str,
    arg_types: &[Type],
    call_span: SourceSpan,
) -> Result<Type, Diagnostic> {
    if !is_generic {
        return Ok(declared_return.clone());
    }
    let mut subst: std::collections::HashMap<String, Type> = std::collections::HashMap::new();
    for (declared, arg_ty) in declared_params.into_iter().zip(arg_types.iter()) {
        if let Err(conflict) = type_compat::unify(declared, arg_ty, &mut subst) {
            let (code, prefix) = if is_fallback_combinator(call_name) {
                (DiagnosticCode::FallbackType, "E_FALLBACK_TYPE: ")
            } else {
                (DiagnosticCode::FnTypeArgConflict, "")
            };
            let message = format!(
                "{}conflicting type arguments for type parameter \
                 '{}' in call to '{}': {} vs {}",
                prefix, conflict.param, call_name, conflict.existing, conflict.incoming
            );
            return Err(Diagnostic::error(message)
                .with_code(code)
                .with_label(DiagnosticLabel::new(call_span, "conflicting type argument")));
        }
    }
    let substituted = type_resolution::substitute_type_params(declared_return, &subst);
    if matches!(substituted, Type::TypeParam(_) | Type::ScalarParam(_)) {
        return Err(Diagnostic::error(format!(
            "cannot infer type argument(s) for generic call to '{}': \
             result type is undetermined",
            call_name
        ))
        .with_code(DiagnosticCode::FnTypeArgUnresolved)
        .with_label(DiagnosticLabel::new(call_span, "unresolved type argument")));
    }
    Ok(substituted)
}

/// Compile an `Expr` from the AST into a `CompiledExpr`, with guard context.
///
/// When `current_guard` is Some, references to names guarded by a different
/// guard will produce a diagnostic error about unsafe unguarded references.
///
/// Thin wrapper: delegates to `compile_expr_guarded_with_expected` with `None`
/// for `expected_type` (task #4701 α substrate — PRD §6).
#[allow(clippy::only_used_in_recursion)]
pub(crate) fn compile_expr_guarded(
    expr: &reify_ast::Expr,
    scope: &CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    diagnostics: &mut Vec<Diagnostic>,
    current_guard: Option<&ValueCellId>,
    lambda_counter: &mut u32,
) -> CompiledExpr {
    compile_expr_guarded_with_expected(
        expr,
        scope,
        enum_defs,
        functions,
        diagnostics,
        current_guard,
        lambda_counter,
        None,
    )
}

/// Compile an `Expr` with an optional expected type hint for empty-collection-literal
/// arms (task #4701 α — PRD §6 expected-type pushdown).
///
/// `expected_type` is consulted by the `ListLiteral`, `SetLiteral`, and
/// `MapLiteral` arms, and by the `VariantConstruct` arm (task γ #4031 — a
/// pinned generic-enum annotation positionally overrides payload-driven
/// type-argument inference); all other expression kinds ignore it
/// (non-collection recursion stays on `compile_expr_guarded`, which passes
/// `None`).
///
/// When `expected_type` is `None` every arm behaves byte-for-byte as the
/// original `compile_expr_guarded` body (§5.5 non-regression invariant).
/// Production always reaches this via `compile_expr_guarded` → `None`, so
/// production behaviour is unchanged.
///
/// The `Some(…)` path (engaged / kind-mismatch arms) is exercised solely by α's
/// unit tests until the production consumers wire in: β threads the let-binding
/// declared annotation; δ threads the call-argument element type.  Both are
/// tracked under the expected-type-pushdown PRD; the integration gate is ε
/// (#4704).
// `expected_type` is consumed directly by list_engagement / set_engagement /
// map_engagement (non-recursive calls), so clippy::only_used_in_recursion does
// not fire and no allow is needed for it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_expr_guarded_with_expected(
    expr: &reify_ast::Expr,
    scope: &CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    diagnostics: &mut Vec<Diagnostic>,
    current_guard: Option<&ValueCellId>,
    lambda_counter: &mut u32,
    expected_type: Option<&Type>,
) -> CompiledExpr {
    // Bound compiler expression-recursion depth (task #5337) — depth cap plus
    // on-demand stack growth; rationale and tuning live in
    // `crate::recursion_guard`. Past the cap the expression is poisoned
    // (Type::Error, anti-cascade). `with_recursion_guard` is the diagnostic
    // *producer* (it pushes E_EXPR_NESTING_TOO_DEEP, latched to once per
    // outermost entry), so this site only propagates the poison value —
    // `propagate_poison`, not `make_poison_literal`.
    crate::recursion_guard::with_recursion_guard(
        expr.span,
        diagnostics,
        propagate_poison,
        |diagnostics| {
            compile_expr_guarded_with_expected_inner(
                expr,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
                expected_type,
            )
        },
    )
}

/// The enum `object` names when `object.member` is an enum access: the
/// parser's own rule (an identifier naming a known enum, then `.V`), applied
/// with the compile env's bound enum set. The parser knows only the enum names
/// it was seeded with, so an imported enum's `E.V` arrives here as a member
/// access (PRD resolution-unification D-9).
fn enum_access_type_name<'e>(
    object: &'e reify_ast::Expr,
    enum_defs: &[reify_ir::EnumDef],
) -> Option<&'e str> {
    match &object.kind {
        reify_ast::ExprKind::Ident(name) if enum_defs.iter().any(|e| e.name == *name) => Some(name),
        _ => None,
    }
}

/// Lower `type_name.variant`: the variant's value, an unknown-variant Error, or
/// a poison for an unknown enum type.
fn compile_enum_access(
    type_name: &str,
    variant: &str,
    span: reify_core::SourceSpan,
    enum_defs: &[reify_ir::EnumDef],
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    // Look up the enum type in the registry
    if let Some(enum_def) = enum_defs.iter().find(|e| e.name == type_name) {
        if enum_def.contains_variant(variant) {
            CompiledExpr::literal(
                Value::enum_unit(type_name, variant),
                Type::Enum(type_name.to_string()),
            )
        } else {
            diagnostics.push(
                Diagnostic::error(format!(
                    "unknown variant '{}' on enum '{}'",
                    variant, type_name
                ))
                .with_label(DiagnosticLabel::new(span, "unknown variant")),
            );
            CompiledExpr::literal(Value::Undef, Type::Enum(type_name.to_string()))
        }
    } else {
        // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
        make_poison_literal(
            diagnostics,
            Diagnostic::error(format!("unknown enum type '{}'", type_name))
                .with_label(DiagnosticLabel::new(span, "unknown enum")),
        )
    }
}

/// Inner body of [`compile_expr_guarded_with_expected`]. All recursion-depth
/// bounding — the [`RecursionDepthGuard`](crate::recursion_guard::RecursionDepthGuard)
/// cap and the `stacker::maybe_grow` on-demand stack growth — lives in that
/// wrapper and is re-applied at every level because this body's recursive calls
/// go back through it (via `compile_expr_guarded[_with_expected]`), never here.
#[allow(clippy::too_many_arguments)]
fn compile_expr_guarded_with_expected_inner(
    expr: &reify_ast::Expr,
    scope: &CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    diagnostics: &mut Vec<Diagnostic>,
    current_guard: Option<&ValueCellId>,
    lambda_counter: &mut u32,
    expected_type: Option<&Type>,
) -> CompiledExpr {
    match &expr.kind {
        reify_ast::ExprKind::NumberLiteral { value, is_real } => {
            // Int/Real classification (incl. integer-form overflow fallback) is
            // shared with `lower_annotations` via reify_syntax::classify_number_literal
            // so the boundary cannot drift between literal lowering and annotation
            // lowering.
            match reify_ast::classify_number_literal(*value, *is_real) {
                reify_ast::NumberClass::Int(i) => {
                    CompiledExpr::literal(Value::Int(i), Type::Int)
                }
                reify_ast::NumberClass::Real(f) => {
                    CompiledExpr::literal(Value::Real(f), Type::dimensionless_scalar())
                }
                // Mirror site: lower_annotations in annotations.rs handles LossyReal the same way.
                reify_ast::NumberClass::LossyReal(f) => {
                    diagnostics.push(crate::diagnostics::lossy_real_warning(expr.span));
                    CompiledExpr::literal(Value::Real(f), Type::dimensionless_scalar())
                }
            }
        }
        reify_ast::ExprKind::QuantityLiteral { value, unit } => {
            // Route compound unit expressions (Mul/Div/Pow) through resolve_unit_expr,
            // which folds the factor product and dimension vector.  The bare-unit path
            // (UnitExpr::Unit(name)) is left unchanged — it handles affine units like
            // `20degC` correctly via lookup_unit_in_registry / unit_to_scalar (offset
            // applied), whereas resolve_unit_expr rejects ALL offset units.
            let unit = match unit {
                reify_ast::UnitExpr::Unit(name) => name,
                compound @ (reify_ast::UnitExpr::Mul(..)
                | reify_ast::UnitExpr::Div(..)
                | reify_ast::UnitExpr::Pow(..)) => {
                    match scope.unit_registry {
                        Some(registry) => {
                            match resolve_unit_expr(compound, registry, expr.span) {
                                Ok((factor, dimension)) => {
                                    let si_value = value * factor;
                                    if !si_value.is_finite() {
                                        diagnostics.push(
                                            Diagnostic::error(
                                                "overflow in quantity literal: result is not finite"
                                                    .to_string(),
                                            )
                                            .with_label(DiagnosticLabel::new(
                                                expr.span,
                                                "non-finite result",
                                            )),
                                        );
                                        return CompiledExpr::literal(
                                            Value::Undef,
                                            Type::Scalar {
                                                dimension: DimensionVector::DIMENSIONLESS,
                                            },
                                        );
                                    }
                                    return CompiledExpr::literal(
                                        Value::Scalar { si_value, dimension },
                                        Type::Scalar { dimension },
                                    );
                                }
                                Err(e) => {
                                    diagnostics.push(unit_resolve_error_to_diagnostic(&e));
                                    return CompiledExpr::literal(
                                        Value::Undef,
                                        Type::Scalar {
                                            dimension: DimensionVector::DIMENSIONLESS,
                                        },
                                    );
                                }
                            }
                        }
                        None => {
                            // Defensive path: compound units require a unit registry.
                            // This branch is unreachable from entity/param scopes (which
                            // always seed the registry), but emitting a diagnostic here
                            // avoids silent mis-resolution if a compound literal ever
                            // appears in a registry-less bootstrap scope.
                            diagnostics.push(
                                Diagnostic::error(
                                    "compound unit expression requires a unit registry in scope"
                                        .to_string(),
                                )
                                .with_label(DiagnosticLabel::new(expr.span, "compound unit")),
                            );
                            return CompiledExpr::literal(
                                Value::Undef,
                                Type::Scalar {
                                    dimension: DimensionVector::DIMENSIONLESS,
                                },
                            );
                        }
                    }
                }
            };
            // Check the unit registry first (for user-declared units), then fall back to hardcoded.
            let resolved = scope
                .lookup_unit_in_registry(*value, unit)
                .or_else(|| unit_to_scalar(*value, unit));
            match resolved {
                Some((scalar_val, dimension)) => {
                    // Defense-in-depth: reject non-finite si_value from either
                    // lookup_unit_in_registry or unit_to_scalar (overflow, inf literal, etc.)
                    if let Value::Scalar { si_value, .. } = &scalar_val
                        && !si_value.is_finite()
                    {
                        diagnostics.push(
                            Diagnostic::error(
                                "overflow in quantity literal: result is not finite".to_string(),
                            )
                            .with_label(DiagnosticLabel::new(expr.span, "non-finite result")),
                        );
                        return CompiledExpr::literal(
                            Value::Undef,
                            Type::Scalar {
                                dimension: DimensionVector::DIMENSIONLESS,
                            },
                        );
                    }
                    let ty = Type::Scalar { dimension };
                    CompiledExpr::literal(scalar_val, ty)
                }
                None => {
                    diagnostics.push(unit_resolve_error_to_diagnostic(
                        &UnitResolveError::UnknownUnit {
                            name: unit.clone(),
                            span: expr.span,
                        },
                    ));
                    // Return an undef literal with dimensionless scalar type as a fallback.
                    // Using Scalar (not Real) keeps the type system consistent for quantity expressions.
                    CompiledExpr::literal(
                        Value::Undef,
                        Type::Scalar {
                            dimension: DimensionVector::DIMENSIONLESS,
                        },
                    )
                }
            }
        }
        reify_ast::ExprKind::BoolLiteral(b) => {
            CompiledExpr::literal(Value::Bool(*b), Type::Bool)
        }
        reify_ast::ExprKind::StringLiteral(s) => {
            CompiledExpr::literal(Value::String(s.clone()), Type::String)
        }
        reify_ast::ExprKind::Ident(name) => {
            if let Some(unit) = scope.source_unit()
                && let Some(read) = source_unit_paths::compile_bare_name(name, scope, unit)
            {
                return read;
            }
            // Intercept `self` in entity scope — bare `self` resolves to StructureRef(entity_name).
            // In function scopes (is_entity_scope == false), self falls through to "unresolved name".
            if name == "self" && scope.is_entity_scope {
                let self_id = ValueCellId::new(&scope.entity_name, "__self");
                return CompiledExpr::value_ref(
                    self_id,
                    Type::StructureRef(scope.entity_name.clone()),
                );
            }
            // Intercept `none` before scope lookup — it's a language-level keyword.
            // Default inner type is Real; contextual override happens at param/let sites.
            if name == "none" {
                return CompiledExpr::option_none(Type::Option(Box::new(Type::dimensionless_scalar())));
            }
            match scope.resolve(name) {
                Some((id, ty)) => CompiledExpr::value_ref(id.clone(), ty.clone()),
                None => {
                    // Check if this is a collection sub name — delegate to shared helper
                    // that also handles `self.sub_name` in the MemberAccess arm.
                    // Collection sub-names originate from user-declared structures, so they take
                    // precedence over built-in constants (mirroring how scope.resolve already
                    // prioritises user definitions).
                    if scope.collection_sub_names.contains(name.as_str()) {
                        return resolve_collection_sub_to_list(scope, name.as_str());
                    }
                    // Check if this is a single-instance (non-collection) sub — delegate to
                    // the shared helper that also handles `self.<sub>` in the MemberAccess arm.
                    // This makes bare `bolt` ≡ `self.bolt` for single-instance subs, mirroring
                    // how `resolve_collection_sub_to_list` already makes `bolts` ≡ `self.bolts`.
                    // Placed AFTER the collection-sub check (collection subs already
                    // early-returned above) and BEFORE builtins (subs shadow builtins, consistent
                    // with the collection-sub precedence established above).
                    // The `&& !scope.collection_sub_names.contains(...)` conjunct here is
                    // redundant-by-construction: collection subs already early-returned at
                    // the `if scope.collection_sub_names.contains(...)` check above, so
                    // `name` can never be a collection sub at this point.  Contrast with
                    // the identical conjunction in the MemberAccess arm (~L2417), where it
                    // IS load-bearing because there is no preceding early-return for
                    // collection subs in that arm.  Kept here to mirror the MemberAccess
                    // guard and document the helper's precondition at every call site.
                    if scope.sub_component_types.contains_key(name.as_str())
                        && !scope.collection_sub_names.contains(name.as_str())
                    {
                        return resolve_non_collection_sub_to_structure_ref(scope, name.as_str());
                    }
                    // Check built-in constants (pi, tau, …) after scope and collection
                    // sub-name resolution so that user definitions always shadow builtins.
                    if let Some(ce) = crate::constants::resolve_builtin_constant(name) {
                        return ce;
                    }
                    let msg = if let Some(canonical) = crate::constants::builtin_constant_hint(name)
                    {
                        format!("unresolved name: {} (did you mean `{}`?)", name, canonical)
                    } else {
                        format!("unresolved name: {}", name)
                    };
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    make_poison_literal(
                        diagnostics,
                        Diagnostic::error(msg)
                            .with_code(DiagnosticCode::UnresolvedName)
                            .with_label(DiagnosticLabel::new(expr.span, "not found in scope")),
                    )
                }
            }
        }
        reify_ast::ExprKind::BinOp { op, left, right } => {
            // Chained comparison desugaring: `a < b < c` → `And(Lt(a,b), Lt(b,c))`.
            // Detect when the outer op is a comparison and the left operand is also a comparison BinOp.
            if is_comparison_op(op)
                && let reify_ast::ExprKind::BinOp { op: inner_op, .. } = &left.kind
                && is_comparison_op(inner_op)
            {
                let (operands, ops) = flatten_comparison_chain(op, left, right);
                // Compile each operand exactly once
                let compiled_operands: Vec<CompiledExpr> = operands
                    .iter()
                    .map(|e| {
                        compile_expr_guarded(
                            e,
                            scope,
                            enum_defs,
                            functions,
                            diagnostics,
                            current_guard,
                            lambda_counter,
                        )
                    })
                    .collect();
                // Build pairwise comparison nodes
                let mut pairs: Vec<CompiledExpr> = Vec::new();
                for (i, op_str) in ops.iter().enumerate() {
                    match resolve_binop(op_str) {
                        Some(bin_op) => {
                            // §7.2 zero-coercion per pair, as in the single-comparison path.
                            let (lhs, rhs) = coerce_zero_operand(
                                operands[i],
                                compiled_operands[i].clone(),
                                operands[i + 1],
                                compiled_operands[i + 1].clone(),
                            );
                            // Operand-kind + dimension guard for each chained pair
                            // (task-4490/step-8 — same helper as the single-comparison path).
                            // The synthetic BinOp::And fold nodes built below bypass the
                            // logical guard, so no false LogicalOperandNotBool fires.
                            emit_comparison_operand_diagnostics(
                                bin_op,
                                op_str,
                                &lhs.result_type,
                                &rhs.result_type,
                                expr.span,
                                diagnostics,
                            );
                            let result_type =
                                infer_binop_type(bin_op, &lhs.result_type, &rhs.result_type);
                            pairs.push(CompiledExpr::binop(bin_op, lhs, rhs, result_type));
                        }
                        None => {
                            // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                            return make_poison_literal(
                                diagnostics,
                                Diagnostic::error(format!("unknown operator: {}", op_str))
                                    .with_label(DiagnosticLabel::new(
                                        expr.span,
                                        "unrecognized operator",
                                    )),
                            );
                        }
                    }
                }
                // Left-fold pairs into And-chain
                let mut acc = pairs.remove(0);
                for pair in pairs {
                    acc = CompiledExpr::binop(BinOp::And, acc, pair, Type::Bool);
                }
                return acc;
            }

            let mut compiled_left = compile_expr_guarded(
                left,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );
            let mut compiled_right = compile_expr_guarded(
                right,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );
            match resolve_binop(op) {
                Some(bin_op) => {
                    // §7.2 zero-coercion (rule: `coerce_zero_operand`'s rustdoc).
                    // Applied BEFORE `infer_binop_type` so result_type and the
                    // Add/Sub dimension guard below both see the rewritten operands.
                    if matches!(
                        bin_op,
                        BinOp::Eq
                            | BinOp::Ne
                            | BinOp::Lt
                            | BinOp::Le
                            | BinOp::Gt
                            | BinOp::Ge
                            | BinOp::Add
                            | BinOp::Sub
                    ) {
                        (compiled_left, compiled_right) =
                            coerce_zero_operand(left, compiled_left, right, compiled_right);
                    }

                    // Mul/Div (task compiler-type-hygiene β2 amendment round 3): compute
                    // `infer_mul_div_result` exactly ONCE here and reuse the `Result` both
                    // for `result_type` (via `type_compat::mul_div_result_or_placeholder`,
                    // the same fallback `infer_binop_type`'s own Mul/Div arm delegates to)
                    // and for the guards' poison decisions further below. Previously each
                    // site called `infer_mul_div_result` independently, so the guard's
                    // refusal check and this placeholder fallback had to be kept in
                    // lockstep only by convention. `mul_div_inferred` is `Some(_)` (outer)
                    // exactly when `bin_op` is `Mul`/`Div`; the guards' `Some(Err(..))`
                    // matches below rely on that to stay a no-op for every other operator.
                    let mul_div_inferred = matches!(bin_op, BinOp::Mul | BinOp::Div).then(|| {
                        type_compat::infer_mul_div_result(
                            bin_op,
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                        )
                    });

                    let mut result_type = match &mul_div_inferred {
                        Some(inferred) => type_compat::mul_div_result_or_placeholder(
                            inferred.clone(),
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                        ),
                        None => infer_binop_type(
                            bin_op,
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                        ),
                    };

                    // Dimension-scaling for `Scalar<Q> ^ n → Scalar<Q^n>` (task-3805 / PRD §4.3).
                    //
                    // `infer_binop_type(Pow, Scalar{Q}, _)` returns `left.clone() = Scalar{Q}`,
                    // which is correct for `Int ^ Int` and `Real ^ Real` but wrong for `Scalar`
                    // bases — the dimension must be raised to the n-th power.
                    //
                    // The EXACT compile-time integer n is needed to compute `Q^n`, so the
                    // refinement runs here in `expr.rs` where the right `&Expr` AST is in scope.
                    // (See design_decisions in plan.json — `infer_binop_type` only sees types,
                    // not literal values, so it structurally cannot compute `Q^n`.)
                    //
                    // Because `^` binds tighter than unary `-`, `5mm ^ -2` parses as
                    // `5mm ^ (-2)` — the exponent arrives as `UnOp{"-", NumberLiteral{2, false}}`,
                    // not as a negative number literal.  Both shapes are matched.
                    //
                    // Non-integer exponents on dimensioned bases (the error path) are handled
                    // in step-7 via `DiagnosticCode::NonIntegerExponentOnDimensioned`.
                    if bin_op == BinOp::Pow
                        && let Type::Scalar { dimension } = compiled_left.result_type
                        && !dimension.is_dimensionless()
                    {
                            // Extract a signed integer literal from the right AST node.
                            let int_exp: Option<i32> = match &right.kind {
                                reify_ast::ExprKind::NumberLiteral {
                                    value,
                                    is_real: false,
                                } => Some(*value as i32),
                                reify_ast::ExprKind::UnOp { op: unary_op, operand }
                                    if unary_op.as_str() == "-" =>
                                {
                                    match &operand.kind {
                                        reify_ast::ExprKind::NumberLiteral {
                                            value,
                                            is_real: false,
                                        } => Some(-(*value as i32)),
                                        _ => None,
                                    }
                                }
                                _ => None,
                            };
                            if let Some(n) = int_exp {
                                // Guard: exponent must fit in i8 for DimensionVector::pow(i8).
                                // Mirrors units.rs:680-681 (`i8::try_from` pattern).
                                // Lossy `as i8` truncation (e.g. 256 as i8 == 0) would silently
                                // produce a wrong dimension with no diagnostic — exactly the
                                // silent-wrong-dimension class "errors must be noisy" warns about.
                                // (task-4106 / E_EXPONENT_OUT_OF_RANGE)
                                match i8::try_from(n) {
                                    Ok(n_i8) => {
                                        let scaled = dimension.pow(n_i8);
                                        result_type = if scaled.is_dimensionless() {
                                            // `5mm ^ 0` or any Scalar<Q^0> collapses to Real,
                                            // matching the existing BinOp::Div dimensionless→Real
                                            // convention.
                                            Type::dimensionless_scalar()
                                        } else {
                                            Type::Scalar { dimension: scaled }
                                        };
                                    }
                                    Err(_) => {
                                        result_type = make_poison_type(
                                            diagnostics,
                                            Diagnostic::error(format!(
                                                "exponent {n} is out of range for dimensioned `^`; \
                                                 must fit in i8 ([-128, 127])",
                                            ))
                                            .with_code(DiagnosticCode::ExponentOutOfRange)
                                            .with_label(DiagnosticLabel::new(
                                                right.span,
                                                "exponent out of range",
                                            )),
                                        );
                                    }
                                }
                            }
                            // None case: non-integer exponent on dimensioned base
                            // (task-3805 / PRD §4.3 / E_NONINT_EXP_ON_DIMENSIONED).
                            //
                            // A real-valued literal (is_real:true), a non-literal exponent
                            // (identifier, expression, etc.) all fall here.  Poison to
                            // `Type::Error` (anti-cascade) and emit a single diagnostic so
                            // downstream checks see `Type::Error` and suppress follow-on noise.
                            if int_exp.is_none() {
                                result_type = make_poison_type(
                                    diagnostics,
                                    Diagnostic::error(format!(
                                        "non-integer exponent on dimensioned value `{}`; \
                                         only integer-literal exponents are allowed \
                                         (use sqrt for roots)",
                                        compiled_left.result_type,
                                    ))
                                    .with_code(DiagnosticCode::NonIntegerExponentOnDimensioned)
                                    .with_label(DiagnosticLabel::new(
                                        right.span,
                                        "exponent must be an integer literal",
                                    )),
                                );
                            }
                    }

                    // Int-only guard for modulo (task-3916 / spec §5.1 / E_MODULO_REQUIRES_INT).
                    //
                    // `%` is "Int % Int -> Int ONLY"; Real, dimensioned Scalar, Bool, and any
                    // other shape are rejected.  The check is skipped when either operand is
                    // already Type::Error (anti-cascade — a prior unresolved variable should not
                    // produce a spurious secondary ModuloRequiresInt).
                    //
                    // Poison to Type::Error (anti-cascade), matching the Pow guard precedent
                    // (task-3805).  The pure predicate `modulo_operands_are_int` lives in
                    // type_compat.rs (co-located with resolve_binop/infer_binop_type) so it can
                    // be unit-tested independently of the compiler pipeline.
                    if bin_op == BinOp::Mod
                        && !compiled_left.result_type.is_error()
                        && !compiled_right.result_type.is_error()
                        && !type_compat::modulo_operands_are_int(
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                        )
                    {
                        result_type = make_poison_type(
                            diagnostics,
                            Diagnostic::error(format!(
                                "modulo `%` requires Int operands, got `{}` % `{}`",
                                compiled_left.result_type, compiled_right.result_type,
                            ))
                            .with_code(DiagnosticCode::ModuloRequiresInt)
                            .with_label(DiagnosticLabel::new(
                                expr.span,
                                "operands must be Int",
                            )),
                        );
                    }

                    // Dimension compatibility check for Add/Sub
                    if matches!(bin_op, BinOp::Add | BinOp::Sub) {
                        let op_name = if bin_op == BinOp::Add {
                            "addition"
                        } else {
                            "subtraction"
                        };
                        match (&compiled_left.result_type, &compiled_right.result_type) {
                            // Scalar + Scalar with different dimensions
                            (Type::Scalar { dimension: ld }, Type::Scalar { dimension: rd })
                                if ld != rd =>
                            {
                                diagnostics.push(format_dimension_mismatch_diagnostic(
                                    op_name,
                                    &compiled_left.result_type,
                                    &compiled_right.result_type,
                                    expr.span,
                                ));
                            }
                            // Dimensioned Scalar + Int or Int + Dimensioned Scalar
                            (Type::Scalar { dimension }, Type::Int)
                            | (Type::Int, Type::Scalar { dimension })
                            if !dimension.is_dimensionless() => {
                                diagnostics.push(
                                    Diagnostic::error(format!(
                                        "incompatible types in {}: {} vs {}",
                                        op_name,
                                        compiled_left.result_type,
                                        compiled_right.result_type,
                                    ))
                                    .with_label(
                                        DiagnosticLabel::new(
                                            expr.span,
                                            "dimensioned + dimensionless",
                                        ),
                                    ),
                                );
                            }
                            _ => {}
                        }
                    }

                    // Operand-kind guard for `+`/`-` on a DIMENSIONED `Complex`
                    // paired with a bare dimensionless numeric, ANY
                    // dimensioned `Scalar`, or a mismatched-dimension
                    // `Complex` (tasks compiler-type-hygiene follow-up 5163 +
                    // 5219, reusing `E_ArithOperandKind` — shares its
                    // diagnostic emission, via `poison_arith_operand_kind`,
                    // with the β2 Mul/Div guard further below). See
                    // `type_compat::add_sub_dimensioned_complex_reject`'s doc
                    // for the full rationale (all three guarded rows, runtime
                    // Undef pairing, both operand orders, structural
                    // gradualism).
                    //
                    // `infer_binop_type`'s `Add`/`Sub` arm keeps its
                    // pre-existing placeholder UNCHANGED for this pairing;
                    // this guard overrides `result_type` exactly like the
                    // Mul/Div guard overrides its own placeholder below.
                    // A `Direction` operand is the same reject (direction C6).
                    if matches!(bin_op, BinOp::Add | BinOp::Sub)
                        && (type_compat::add_sub_dimensioned_complex_reject(
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                        ) || direction_operators::add_sub_direction_reject(
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                        ))
                    {
                        result_type = poison_arith_operand_kind(
                            diagnostics,
                            op,
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                            expr.span,
                        );
                    }

                    // Operand-kind (and later dimension) guard for comparison ops
                    // (task-4490 / PRD §7.1 / `E_CmpOperandKind`).
                    //
                    // `infer_binop_type` returns `Type::Bool` unconditionally for all six
                    // comparison ops, so `tensor > 0` would silently type-check without
                    // this guard.  `emit_comparison_operand_diagnostics` handles:
                    //   - gradualism early-return on Error/TypeParam operands
                    //   - per-operand kind check (order vs equality acceptance sets)
                    //   - Tensor/Matrix fixit + candidates
                    // Result type stays Bool (no poison — mirrors Implies/And/Or guards).
                    if matches!(
                        bin_op,
                        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                    ) {
                        emit_comparison_operand_diagnostics(
                            bin_op,
                            op,
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                            expr.span,
                            diagnostics,
                        );
                    }

                    // Bool-operand guard for `and`, `or`, and `implies` (task-4490 / PRD §3.4).
                    //
                    // `infer_binop_type` returns `Type::Bool` unconditionally for all three ops,
                    // so without this guard `5 and flag` would silently type-check.  We reject
                    // non-Bool operands for And/Or/Implies and emit `LogicalOperandNotBool`.
                    //
                    // Gradualism: `Type::Error` (poison sentinel) and `Type::TypeParam(_)`
                    // (unresolved auto/generic) pass through silently — emitting a secondary
                    // diagnostic on a poisoned or not-yet-resolved operand would be cascade noise.
                    //
                    // Kleene three-valued RUNTIME eval (`eval_and`, `eval_or`, `eval_implies` in
                    // reify-expr) is NOT changed — only the compile-time guard is added here.
                    // (Prior to task-4490 the Implies guard was uncoded; And/Or had no guard.)
                    if matches!(bin_op, BinOp::And | BinOp::Or | BinOp::Implies) {
                        let lty = &compiled_left.result_type;
                        let rty = &compiled_right.result_type;
                        let left_bad =
                            !matches!(lty, Type::Bool | Type::Error | Type::TypeParam(_));
                        let right_bad =
                            !matches!(rty, Type::Bool | Type::Error | Type::TypeParam(_));
                        if left_bad {
                            diagnostics.push(
                                Diagnostic::error(format!(
                                    "{op} left operand must be Bool, got `{}`",
                                    lty,
                                ))
                                .with_code(DiagnosticCode::LogicalOperandNotBool)
                                .with_label(DiagnosticLabel::new(
                                    left.span,
                                    "expected Bool here",
                                )),
                            );
                        }
                        if right_bad {
                            diagnostics.push(
                                Diagnostic::error(format!(
                                    "{op} right operand must be Bool, got `{}`",
                                    rty,
                                ))
                                .with_code(DiagnosticCode::LogicalOperandNotBool)
                                .with_label(DiagnosticLabel::new(
                                    right.span,
                                    "expected Bool here",
                                )),
                            );
                        }
                    }

                    // Operand-kind guard for `*`/`/` (task compiler-type-hygiene β2,
                    // INV-COMP-3, `E_ArithOperandKind`).
                    //
                    // `infer_binop_type`'s `Mul`/`Div` arm delegates to
                    // `infer_mul_div_result`, which returns `Err(OperandKinds)` for any
                    // operand-kind pairing the runtime evaluator (`eval_mul`/`eval_div`)
                    // has no intentional arm for — a structural, kind-level
                    // `Value::Undef`. See `infer_mul_div_result`'s doc for the full
                    // supported/unsupported partition, pinned against the β1 runtime
                    // truth table. The refusal itself was already computed once, above,
                    // into `mul_div_inferred` — reused here instead of calling
                    // `infer_mul_div_result` a second time.
                    //
                    // Gradualism: skip (no poison, no diagnostic) when either operand
                    // matches `type_compat::is_mul_div_gradualism_skip` — mirrors the
                    // Cmp/logical guards' Error/TypeParam skip (PRD decision 3 / §8 row 8),
                    // extended to also defer on `Projection`/`ScalarParam` operands. See
                    // that predicate's doc for the full per-variant rationale, including
                    // why `Type::Applied`/`Type::StructureRef`/`Type::Union` are
                    // deliberately NOT deferred (hard-erroring on those, rather than
                    // silently mistyping to `Int` as before this guard existed, is this
                    // task's entire purpose).
                    //
                    // Unlike the Cmp/logical guards (which keep their unconditional `Bool`
                    // result), this guard POISONS `result_type` to `Type::Error` — `*`/`/`
                    // produce a value type, so a mistyped product must stop follow-on
                    // cascades on that value (mirrors the Pow/Mod poison precedent).
                    // Diagnostic emission is shared with the Add/Sub dimensioned-Complex
                    // guard above via `poison_arith_operand_kind`.
                    //
                    // A supported pairing whose combined dimension overflows `Rational`
                    // (`Err(DimensionOverflow)`) is poisoned with its own code,
                    // `E_DIMENSION_EXPONENT_OVERFLOW`; no operand of that pairing is a
                    // gradualism skip, since only concrete dimensions can overflow.
                    if let Some(Err(MulDivRefusal::OperandKinds)) = &mul_div_inferred
                        && !type_compat::is_mul_div_gradualism_skip(&compiled_left.result_type)
                        && !type_compat::is_mul_div_gradualism_skip(&compiled_right.result_type)
                    {
                        result_type = poison_arith_operand_kind(
                            diagnostics,
                            op,
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                            expr.span,
                        );
                    } else if let Some(Err(MulDivRefusal::DimensionOverflow)) = &mul_div_inferred {
                        result_type = poison_dimension_overflow(
                            diagnostics,
                            op,
                            &compiled_left.result_type,
                            &compiled_right.result_type,
                            expr.span,
                        );
                    }

                    CompiledExpr::binop(bin_op, compiled_left, compiled_right, result_type)
                }
                None => {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!("unknown operator: {}", op))
                            .with_label(DiagnosticLabel::new(expr.span, "unrecognized operator")),
                    )
                }
            }
        }
        reify_ast::ExprKind::UnOp { op, operand } => {
            let compiled_operand = compile_expr_guarded(
                operand,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );
            match resolve_unop(op) {
                Some(un_op) => {
                    let result_type = match un_op {
                        UnOp::Not => Type::Bool,
                        UnOp::Neg => compiled_operand.result_type.clone(),
                    };
                    CompiledExpr::unop(un_op, compiled_operand, result_type)
                }
                None => {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!("unknown unary operator: {}", op))
                            .with_label(DiagnosticLabel::new(expr.span, "unrecognized operator")),
                    )
                }
            }
        }
        reify_ast::ExprKind::Range {
            lower,
            upper,
            lower_inclusive,
            upper_inclusive,
        } => {
            let compiled_lower = lower.as_ref().map(|e| {
                compile_expr_guarded(
                    e,
                    scope,
                    enum_defs,
                    functions,
                    diagnostics,
                    current_guard,
                    lambda_counter,
                )
            });
            let compiled_upper = upper.as_ref().map(|e| {
                compile_expr_guarded(
                    e,
                    scope,
                    enum_defs,
                    functions,
                    diagnostics,
                    current_guard,
                    lambda_counter,
                )
            });
            // Dimensional checking: both bounds must have the same dimension
            if let (Some(lo), Some(hi)) = (&compiled_lower, &compiled_upper) {
                match (&lo.result_type, &hi.result_type) {
                    (Type::Scalar { dimension: ld }, Type::Scalar { dimension: rd })
                        if ld != rd =>
                    {
                        diagnostics.push(format_dimension_mismatch_diagnostic(
                            "range",
                            &lo.result_type,
                            &hi.result_type,
                            expr.span,
                        ));
                    }
                    (Type::Scalar { dimension }, Type::Int)
                    | (Type::Int, Type::Scalar { dimension })
                    if !dimension.is_dimensionless() => {
                        diagnostics.push(
                            Diagnostic::error(format!(
                                "incompatible types in range: {} vs {}",
                                lo.result_type, hi.result_type,
                            ))
                            .with_label(DiagnosticLabel::new(
                                expr.span,
                                "dimensioned + dimensionless",
                            )),
                        );
                    }
                    _ => {}
                }
            }
            // Infer the element type from whichever bound is present.
            // NOTE: the parser (lower_range_expr) always provides both lower
            // and upper via `?`, so both being None is an ICE path that is
            // unreachable from user code.
            let element_type = compiled_lower
                .as_ref()
                .map(|e| &e.result_type)
                .or_else(|| compiled_upper.as_ref().map(|e| &e.result_type))
                .cloned()
                .unwrap_or_else(|| {
                    // Anti-cascade (task-1921): Type::Error fallback keeps the ICE diagnostic
                    // from cascading into downstream type-mismatch errors.
                    make_poison_type(
                        diagnostics,
                        Diagnostic::error(
                            "internal compiler error: range has no bounds; cannot infer element type",
                        )
                        .with_label(DiagnosticLabel::new(expr.span, "ICE: no lower or upper bound")),
                    )
                });
            let result_type = Type::range(element_type);
            CompiledExpr::range_constructor(
                compiled_lower,
                compiled_upper,
                *lower_inclusive,
                *upper_inclusive,
                result_type,
            )
        }
        reify_ast::ExprKind::FunctionCall { name, args, arg_names } => {
            // ── task 5494: same-module structure declared BELOW this fn ─────
            //
            // Checked before ANY `scope.template_registry` read: a structure
            // declared below is absent from the registry, so a later read would
            // misclassify the ctor (the `auto`-arg gate below), or fall through
            // to the zero-arg return-type fallback, which merely WARNS and
            // lowers a generic `FunctionCall` returning `Real` instead of `Foo`.
            if let Some(diagnostic) = later_declared_structure_error(scope, name, expr.span) {
                return make_poison_literal(diagnostics, diagnostic);
            }
            if name == "present"
                && let Some(unit) = scope.source_unit()
                && let Some(read) =
                    source_unit_paths::compile_presence(args, arg_names, scope, unit, functions)
            {
                return read;
            }

            // ── task 3808 (δ): semantic gate — reject `auto` in function-call args ──
            // Named-arg `auto` (both strict `ExprKind::Auto { free: false }` and free
            // `ExprKind::Auto { free: true }`) is valid only at a BINDING SITE (sub
            // override, param default, etc.).  When it appears as an argument to a
            // non-structure callee, emit `AutoNotAtBindingSite` (E_AUTO_NOT_AT_BINDING_SITE)
            // and return a poison literal to suppress cascading type errors.
            //
            // Structure construction (`Bolt(length: auto)`) is explicitly exempt:
            // named-arg `auto` at a construction site adopts determinacy-Auto on the
            // field cell (task ε).  The exemption reuses the identical condition from the
            // task 3540 (SIR-α) StructureInstanceCtor branch below, so the gate decision
            // and the ctor-vs-function dispatch stay in sync.
            //
            // Positional `auto` is already a parse error (α), so any `ExprKind::Auto`
            // in `args` at this arm necessarily came from a named arg.  Scanning raw AST
            // args before any compilation avoids wasted effort on poisoned subtrees.
            // Only the first offending arg is reported (anti-cascade; task-448/1912/1921).
            let is_structure_ctor = scope
                .template_registry
                .and_then(|r| r.get(name.as_str()))
                .map(|t| t.entity_kind == EntityKind::Structure)
                .unwrap_or(false);
            if !is_structure_ctor
                && let Some(poison) = reject_auto_in_arg_list(
                    args,
                    || format!("a function-call argument (function '{}')", name),
                    diagnostics,
                )
            {
                return poison;
            }

            // ── Determinacy intrinsic scope guard (det-α step-6) ──────────────────
            // `AllParamsDetermined` / `AllGeometryDetermined` are COMPILER SUGAR that
            // `compile_purpose` desugars into a reflective `forall` BEFORE
            // `compile_expr` is ever called.  Any call that reaches this arm was NOT
            // desugared — it was used outside a purpose-body top-level constraint
            // (e.g. inside a structure or function body).  Emit
            // `E_DETERMINACY_INTRINSIC_SCOPE` and return a non-cascading poison
            // literal; do NOT fall through to overload resolution (invariant A3).
            if determinacy_intrinsic_member(name).is_some() {
                return make_poison_literal(
                    diagnostics,
                    Diagnostic::error(format!(
                        "E_DETERMINACY_INTRINSIC_SCOPE: `{}` is a purpose-body \
                         determinacy intrinsic and may only appear as a top-level \
                         constraint inside a purpose body",
                        name
                    ))
                    .with_label(DiagnosticLabel::new(
                        expr.span,
                        "intrinsic used here",
                    ))
                    .with_code(DiagnosticCode::DeterminacyIntrinsicScope),
                );
            }

            // Intercept `some(expr)` before general function resolution.
            // some() is a language-level constructor, not a user-defined function.
            if name == "some" {
                if !check_arg_count_exact("some", args.len(), 1, expr.span, diagnostics) {
                    // Anti-cascade (task-448/task-1912/task-1921): helper pushes; propagate poison.
                    return propagate_poison();
                }
                let inner = compile_expr_guarded(
                    &args[0],
                    scope,
                    enum_defs,
                    functions,
                    diagnostics,
                    current_guard,
                    lambda_counter,
                );
                let result_type = Type::Option(Box::new(inner.result_type.clone()));
                return CompiledExpr::option_some(inner, result_type);
            }

            // ── task 3991 (structural-query δ): filter(entity_ref_list, Trait) ──────
            // Intercept `filter(list, TraitName)` BEFORE generic resolution.
            // When the 2nd arg is an identifier resolving to a known trait name
            // (scope.trait_members contains it), lower it to a
            // `Type::TraitObject(name)` marker literal and emit a
            // `FunctionCall { name:"filter", args:[list, marker] }` typed as
            // the list's result type.  This preserves the type information
            // across the compiler→eval boundary for the apply_trait_filters
            // post-pass in reify-eval (which sees CompiledExprs, not Values).
            //
            // Suppressed when a user `fn filter` exists (mirrors the generate
            // guard) — user definitions take precedence.
            //
            // PRD §9: lambda/value-predicate 2nd arg is OUT OF SCOPE for v1.
            if name == "filter"
                && args.len() == 2
                && !functions.iter().any(|f| f.name == "filter")
            {
                let arg1 = &args[1];
                if let reify_ast::ExprKind::Ident(trait_name) = &arg1.kind {
                    if scope.trait_members.contains_key(trait_name.as_str()) {
                        // Known trait name → compile arg0 (the list), lower arg1
                        // to a trait marker, return typed FunctionCall.
                        let list_expr = compile_expr_guarded(
                            &args[0],
                            scope,
                            enum_defs,
                            functions,
                            diagnostics,
                            current_guard,
                            lambda_counter,
                        );
                        let list_type = list_expr.result_type.clone();
                        let trait_marker = CompiledExpr::literal(
                            Value::String(trait_name.clone()),
                            Type::TraitObject(trait_name.clone()),
                        );
                        let compiled_args = vec![list_expr, trait_marker];
                        let content_hash = {
                            let mut h = ContentHash::of(&[TAG_FUNCTION_CALL])
                                .combine(ContentHash::of_str("std::filter"));
                            for arg in &compiled_args {
                                h = h.combine(arg.content_hash);
                            }
                            h
                        };
                        return CompiledExpr {
                            kind: CompiledExprKind::FunctionCall {
                                function: ResolvedFunction {
                                    name: "filter".to_string(),
                                    qualified_name: "std::filter".to_string(),
                                },
                                args: compiled_args,
                            },
                            result_type: list_type,
                            content_hash,
                        };
                    } else {
                        // Ident NOT in trait_members.  Distinguish: a known
                        // value binding in scope (user passed the wrong thing)
                        // vs a truly unknown name.  The lambda branch already
                        // emits a "not supported" message; mirror it here so
                        // the user gets scope-accurate guidance (not a
                        // misleading "declare this trait" hint).
                        let is_value_binding = scope.resolve(trait_name.as_str()).is_some()
                            || scope.collection_sub_names.contains(trait_name.as_str())
                            || scope.sub_component_types.contains_key(trait_name.as_str());
                        if is_value_binding {
                            return make_poison_literal(
                                diagnostics,
                                Diagnostic::error(format!(
                                    "filter(): '{}' is a value binding, not a trait name \
                                     — value-predicate filter is not supported in v1 (PRD §9); \
                                     use a declared trait name, e.g. filter(self.descendants, Bolt)",
                                    trait_name
                                ))
                                .with_label(DiagnosticLabel::new(
                                    arg1.span,
                                    "value binding, not a trait",
                                )),
                            );
                        }
                        // Truly unknown name → UnresolvedTrait diagnostic.
                        return make_poison_literal(
                            diagnostics,
                            Diagnostic::error(format!(
                                "unresolved trait: '{}' — use a declared trait name \
                                 as the 2nd arg to filter()",
                                trait_name
                            ))
                            .with_label(DiagnosticLabel::new(
                                arg1.span,
                                "not a known trait",
                            ))
                            .with_code(DiagnosticCode::UnresolvedTrait),
                        );
                    }
                } else if matches!(&arg1.kind, reify_ast::ExprKind::Lambda { .. }) {
                    // Lambda 2nd arg → out-of-scope per PRD §9; emit diagnostic.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(
                            "filter(): lambda/value-predicate 2nd arg not supported \
                             in v1 (PRD §9); use a trait name, e.g. filter(self.descendants, Bolt)"
                                .to_string(),
                        )
                        .with_label(DiagnosticLabel::new(
                            arg1.span,
                            "lambda predicate not supported",
                        )),
                    );
                } else {
                    // Non-Ident, non-Lambda 2nd arg — fall through to generic
                    // resolution so normal overload errors apply.
                }
            }

            // ── task 5015 (M-WHOLE γ): cost(entity_ref_list) subtree-cost aggregate ─
            // Intercept `cost(arg)` BEFORE generic resolution. `cost(arg)` compiles
            // arg0 (typically `self.descendants` or `filter(self.descendants,
            // Costed)`) and emits a `FunctionCall { name:"cost", args:[arg0] }`
            // typed `Type::Scalar { dimension: DimensionVector::MONEY }` (== the
            // `Money` alias, per type_resolution.rs), so a `let x : Money =
            // cost(...)` annotation type-checks immediately with NO overload-
            // resolution error. This preempts overload resolution entirely (return
            // is unconditional once the guard below matches).
            //
            // The eval-side rewrite (`apply_cost_aggregation`,
            // reify-eval/src/structural_query.rs) turns this into
            // `[ValueRef(line_cost) for each Costed descendant].sum` AFTER
            // self.descendants/filter(...) have been reduced to a list_literal —
            // mirrors the landed `filter(_,Trait)` compile intercept + eval
            // rewrite-pass mechanism (task 3991) immediately above.
            //
            // Suppressed when a user `fn cost` exists (mirrors filter/generate) —
            // user definitions take precedence.
            if name == "cost" && args.len() == 1 && !functions.iter().any(|f| f.name == "cost") {
                let arg0 = compile_expr_guarded(
                    &args[0],
                    scope,
                    enum_defs,
                    functions,
                    diagnostics,
                    current_guard,
                    lambda_counter,
                );
                let compiled_args = vec![arg0];
                let content_hash = {
                    let mut h = ContentHash::of(&[TAG_FUNCTION_CALL])
                        .combine(ContentHash::of_str("std::cost"));
                    for arg in &compiled_args {
                        h = h.combine(arg.content_hash);
                    }
                    h
                };
                return CompiledExpr {
                    kind: CompiledExprKind::FunctionCall {
                        function: ResolvedFunction {
                            name: "cost".to_string(),
                            qualified_name: "std::cost".to_string(),
                        },
                        args: compiled_args,
                    },
                    result_type: Type::Scalar {
                        dimension: DimensionVector::MONEY,
                    },
                    content_hash,
                };
            }

            // ── task 3994 (structural-query ζ): seed generate's index param to Int ──
            // `generate(n, |i| …)` types the index param `i` as `Int` (PRD §2.3 /
            // §10 Q4).  Unannotated lambda params otherwise default to
            // `dimensionless_scalar` (Real) (this arm's Lambda case, ~line 4360),
            // which would type the result cell `List<Real>` while the runtime
            // values are `Value::Int(idx)` — a static/runtime kind mismatch.  When
            // the 2nd arg is a single-param UNANNOTATED lambda, compile a CLONE
            // whose sole param carries a `Named { "Int" }` annotation; the Lambda
            // arm resolves it via `resolve_type_name("Int") → Type::Int`, reusing
            // the existing capture analysis unchanged.  Cloning avoids mutating the
            // borrowed input AST.
            //
            // Scoped to the builtin path: a user-defined `fn generate(…)` is
            // dispatched as a `UserFunctionCall` below (carrying its own declared
            // param types), so the seed is suppressed when `generate` resolves to a
            // user function — it must not shadow a user definition.
            let generate_int_seeded_lambda: Option<reify_ast::Expr> = if name == "generate"
                && args.len() == 2
                && !functions.iter().any(|f| f.name == "generate")
                && let reify_ast::ExprKind::Lambda { params, .. } = &args[1].kind
                && params.len() == 1
                && params[0].type_expr.is_none()
            {
                let mut seeded = args[1].clone();
                if let reify_ast::ExprKind::Lambda { params, .. } = &mut seeded.kind {
                    params[0].type_expr = Some(reify_ast::TypeExpr {
                        kind: reify_ast::TypeExprKind::Named {
                            name: "Int".to_string(),
                            type_args: Vec::new(),
                        },
                        span: params[0].span,
                    });
                }
                Some(seeded)
            } else {
                None
            };

            // ── task-4703 δ: argument-position push-down (PRD §6/§7) ────────
            //
            // Zero-regression short-circuit: if there are no empty collection-literal
            // args (the overwhelming majority of calls), or if this is a structure-ctor
            // call (which has its own positional/named binder), skip push-down entirely
            // and compile args via the existing loop byte-for-byte.
            //
            // Otherwise (step-8: multi-overload generalization):
            //   Phase 1 — compile non-empty args first (needed both for candidate
            //              filtering AND for building the type-param substitution map
            //              once a candidate is selected).
            //   Filter  — among same-name/arity user fns, keep only candidates whose
            //              param types are compatible (via unify) with every non-empty
            //              arg's compiled type.  Engage push-down ONLY when exactly
            //              ONE candidate survives; otherwise fall back to the existing
            //              path per §10.2 (preserves today's warning + Real default).
            //   Phase 2 — substitute each empty-coll arg's param type; if the element
            //              slot is concrete, compile with expected_type=Some(param_type')
            //              so α's Resolve arm types the literal with no warning.
            //              If still TypeParam: emit TypeUndetermined (step-6).
            let compiled_args: Vec<CompiledExpr> = 'coll_pushdown: {
                // Shared fallback: compile all args via the existing generate-seeded loop.
                // Used when push-down does not engage (structure-ctor or no empty-coll args).
                macro_rules! existing_path {
                    () => {
                        args.iter()
                            .enumerate()
                            .map(|(i, arg)| {
                                let to_compile = match (i, &generate_int_seeded_lambda) {
                                    (1, Some(seeded)) => seeded,
                                    _ => arg,
                                };
                                compile_expr_guarded(
                                    to_compile,
                                    scope,
                                    enum_defs,
                                    functions,
                                    diagnostics,
                                    current_guard,
                                    lambda_counter,
                                )
                            })
                            .collect()
                    };
                }

                // Short-circuit: structure ctors and calls with no empty-coll args.
                if is_structure_ctor || !args.iter().any(is_empty_coll_literal) {
                    break 'coll_pushdown existing_path!();
                }

                // Gather same-name/arity user fns.
                let same_name_fns: Vec<_> = functions
                    .iter()
                    .filter(|f| f.name == *name && f.params.len() == args.len())
                    .collect();

                if same_name_fns.is_empty() {
                    break 'coll_pushdown existing_path!();
                }

                // Phase 1: compile non-empty args (needed for candidate filtering and
                // for the type-param substitution map once a unique candidate is found).
                // Non-empty arg slots are filled; empty-coll slots remain None.
                let mut compiled: Vec<Option<CompiledExpr>> =
                    (0..args.len()).map(|_| None).collect();

                for (i, arg) in args.iter().enumerate() {
                    if is_empty_coll_literal(arg) {
                        continue;
                    }
                    let to_compile = match (i, &generate_int_seeded_lambda) {
                        (1, Some(seeded)) => seeded,
                        _ => arg,
                    };
                    compiled[i] = Some(compile_expr_guarded(
                        to_compile,
                        scope,
                        enum_defs,
                        functions,
                        diagnostics,
                        current_guard,
                        lambda_counter,
                    ));
                }

                // Filter candidates by type-parameter binding conflicts from non-empty args.
                // NOTE: `unify` is conservative — its only error case is a TypeParam
                // double-bind conflict.  Concrete structural mismatches (e.g. a `Force`
                // param vs a `Length` arg) return `Ok` while binding nothing, so this
                // filter does NOT exclude concretely-incompatible overloads.  The
                // downstream `resolve_function_overload` call handles concrete-overload
                // disambiguation; this filter's role is narrowing when type-param
                // unification conflicts reveal which same-name overloads are incompatible
                // with the non-empty args.
                // A candidate survives only when all non-empty-arg unifications succeed
                // without TypeParam conflicts.
                let candidates: Vec<_> = same_name_fns
                    .iter()
                    .filter(|f| {
                        args.iter()
                            .enumerate()
                            .filter(|(_, arg)| !is_empty_coll_literal(arg))
                            .all(|(i, _)| {
                                let compiled_type =
                                    &compiled[i].as_ref().unwrap().result_type;
                                let mut tmp = std::collections::HashMap::new();
                                type_compat::unify(
                                    &f.params[i].1,
                                    compiled_type,
                                    &mut tmp,
                                )
                                .is_ok()
                            })
                    })
                    .copied()
                    .collect();

                // §10.2: engage push-down only when a unique candidate survives.
                // When 0 or >1 candidates survive, fall back to the existing path:
                // reuse the already-compiled non-empty args and compile empty args
                // normally (today's warning + Real default), preserving the existing
                // overload-resolution outcome byte-for-byte.
                if candidates.len() != 1 {
                    let compiled_args = args
                        .iter()
                        .enumerate()
                        .map(|(i, arg)| {
                            if !is_empty_coll_literal(arg) {
                                // Non-empty: reuse Phase 1 result (avoids double-compilation
                                // and duplicate diagnostics for args that already failed).
                                compiled[i].take().unwrap()
                            } else {
                                // Empty coll literal: compile without push-down (existing path).
                                compile_expr_guarded(
                                    arg,
                                    scope,
                                    enum_defs,
                                    functions,
                                    diagnostics,
                                    current_guard,
                                    lambda_counter,
                                )
                            }
                        })
                        .collect();
                    break 'coll_pushdown compiled_args;
                }

                let candidate = candidates[0];

                // Build type-param substitution from non-empty args + selected candidate.
                // Conflicts are silently ignored here; the existing unify pass in the
                // Resolved arm catches them and emits FnTypeArgConflict with full context.
                let mut subst: std::collections::HashMap<String, Type> =
                    std::collections::HashMap::new();

                for (i, _) in args
                    .iter()
                    .enumerate()
                    .filter(|(_, arg)| !is_empty_coll_literal(arg))
                {
                    let _ = type_compat::unify(
                        &candidate.params[i].1,
                        &compiled[i].as_ref().unwrap().result_type,
                        &mut subst,
                    );
                }

                // Phase 2: compile each empty-coll arg with expected_type derived
                // from the substituted candidate parameter type.
                for (i, arg) in args.iter().enumerate() {
                    if !is_empty_coll_literal(arg) {
                        continue;
                    }
                    let param_type_subst = type_resolution::substitute_type_params(
                        &candidate.params[i].1,
                        &subst,
                    );

                    // Classify this empty-coll arg via the 3-state helper and
                    // act on the result directly — no duplicate pattern matching.
                    match push_down_expected_for_empty_coll(&arg.kind, &param_type_subst) {
                        PushDownResult::Concrete(expected_type) => {
                            // Concrete element — push as expected_type so α's Resolve
                            // arm types the literal directly (no warning).
                            compiled[i] = Some(compile_expr_guarded_with_expected(
                                arg,
                                scope,
                                enum_defs,
                                functions,
                                diagnostics,
                                current_guard,
                                lambda_counter,
                                Some(&expected_type),
                            ));
                        }
                        PushDownResult::UnboundParam { kind_name, display } => {
                            // Unbound type-param — emit TypeUndetermined and poison the
                            // entire call (anti-cascade; mirrors FnTypeArgUnresolved/
                            // FnTypeArgConflict arms).
                            return make_poison_literal(
                                diagnostics,
                                Diagnostic::error(format!(
                                    "cannot determine element type of empty {} literal \
                                     for type parameter {}",
                                    kind_name, display
                                ))
                                .with_code(DiagnosticCode::TypeUndetermined)
                                .with_label(DiagnosticLabel::new(
                                    arg.span,
                                    "empty literal with undetermined element type",
                                )),
                            );
                        }
                        PushDownResult::NoMatch => {
                            // Kind mismatch (e.g. ListLiteral vs Map<K,V> param) —
                            // fall through to the default compile path with no push-down.
                            compiled[i] = Some(compile_expr_guarded_with_expected(
                                arg,
                                scope,
                                enum_defs,
                                functions,
                                diagnostics,
                                current_guard,
                                lambda_counter,
                                None,
                            ));
                        }
                    }
                }

                compiled
                    .into_iter()
                    .map(|opt| opt.expect("all args compiled in push-down"))
                    .collect()
            };

            let arg_types: Vec<Type> = compiled_args
                .iter()
                .map(|a| a.result_type.clone())
                .collect();

            // ── task 3540 (SIR-α): structure-instance ctor lowering ─────────
            // When the callee name resolves to a `structure def`
            // `TopologyTemplate` in `scope.template_registry`, emit a
            // `StructureInstanceCtor` instead of a stdlib `FunctionCall`
            // (precedence over `eval_builtin` — design-decision-2). Identity
            // is `(type_name, version)`; `type_id` is a baked
            // `StructureTypeId(0)` placeholder re-stamped by name on any
            // registry-keyed path (esc-3540-177 RULING 2). `version` is read
            // from the `@version(N)` accessor `template.version()`
            // (esc-3540-176 / RULING 3). Positional args bind to the
            // template's `Param` cells in declaration order; uncovered params
            // contribute their `default_expr`.
            if let Some(registry) = scope.template_registry
                && let Some(template) = registry.get(name.as_str())
                && template.entity_kind == EntityKind::Structure
            {
                // The source-unit mode binds over the declared parameters, view
                // (b) below, so an argument for an `auto` parameter reaches the
                // instance request instead of a lenient `__arg{i}` slot.
                let in_source_unit = scope.source_unit().is_some();
                let params: Vec<(&str, Option<&CompiledExpr>)> = template
                    .value_cells
                    .iter()
                    .filter(|vc| {
                        if in_source_unit {
                            is_declared_param(vc)
                        } else {
                            matches!(vc.kind, ValueCellKind::Param)
                        }
                    })
                    .map(|vc| (vc.id.member.as_str(), vc.default_expr.as_ref()))
                    .collect();
                // ── Two read-only VIEWS for the ε diagnostics below ───────────
                // Both are deliberately NOT the `params` binding vec above, which
                // answers a third question ("which cells can a positional bind
                // to?"). `param x : T = auto` / `auto(free)` lowers to
                // `ValueCellKind::Auto { free }` (`entity.rs`,
                // `build_param_value_cell_decl`), so an auto-declared param is a
                // param the author WROTE but not a slot a positional can bind to.
                //
                // THE IR CANNOT DISTINGUISH AN AUTO PARAM FROM AN AUTO LET.
                // `let m : T = auto` inside a structure lowers to the SAME
                // `ValueCellKind::Auto { free }` cell (`entity.rs`, the auto-let
                // branch) — verified by probe, not assumed. `visibility` is the
                // only discriminator carried today, and it is a heuristic, not a
                // proof: a param defaults to `Public`
                // (`priv_flag_to_visibility(param.is_priv)`) and a let defaults to
                // `Private`, but `priv param x : T = auto` and
                // `pub let m : T = auto` both compile and both invert it. The
                // durable fix is to carry the origin explicitly (a `from_param`
                // discriminant on the `Auto` variant, or a declared-param name list
                // built alongside `value_cells` in `entity.rs`) — an IR change
                // across ~86 `ValueCellKind::Auto` sites in six crates, outside ε's
                // diagnostics-only remit and outside this task's declared file set.
                // A follow-up task is filed for it (steward, esc-5303-9).
                //
                // Because no single predicate is right for every shape, the two
                // diagnostics take the view that is SAFE IN THEIR OWN DIRECTION.

                // (a) The externally-settable member set — WIDE on purpose, and
                // evaluated LAZILY at its single use site rather than materialized
                // here (see `is_settable_member` below). Used only to SUPPRESS
                // `CtorUnknownField`, so over-inclusion can only make the
                // diagnostic stay silent; it can never make it assert a falsehood.
                // Every ambiguous `Auto` cell is included, so neither
                // `priv param x : T = auto` nor an auto let can produce a false
                // "has no parameter with that name". This is the same predicate
                // already used by `connect.rs` and `traits.rs`. Matching on the
                // VARIANT, not on `free`, covers strict `auto` and `auto(free)`.

                // (b) The declared-param COUNT — the number `CtorArity` prints as
                // its ceiling, so unlike (a) it must be a number the source
                // actually supports. An `Auto` cell counts only when its
                // `visibility` says param (`Public`); a `Private` `Auto` cell is
                // read as an auto LET and excluded. That is what keeps the ceiling
                // off an auto let — counting one inflated the ceiling into a claim
                // the source contradicts (`expects at most 2 arguments` on a
                // structure declaring ONE param plus an auto let) and silenced the
                // param-less case entirely.
                //
                // KNOWN RESIDUAL, pinned by
                // `priv_auto_param_is_read_as_an_auto_let_by_the_arity_ceiling`:
                // `priv param x : T = auto` is `Private` `Auto` and is therefore
                // read as a let, understating the ceiling by one. No predicate over
                // today's IR can be right for both that shape and a plain auto let
                // — they are byte-identical cells — so this picks the reading that
                // is correct for every shape in the corpus (`examples/*.ri` contains
                // auto lets and zero `priv param … = auto`) and the one that matches
                // `priv`'s own meaning: a private member is not part of the
                // constructor's externally-settable surface. Only the origin-carrying
                // IR change described above removes the ambiguity for good.
                let declared_count = template
                    .value_cells
                    .iter()
                    .filter(|vc| is_declared_param(vc))
                    .count();
                // --- By-name binder (task-4522) ---
                // Named arg `p` binds to the template param named `p`;
                // positional (None) args fill the next declaration-order
                // param not already bound by a named arg.  ordered_args is
                // emitted in template param-declaration order; uncovered
                // params with a default_expr contribute to `defaults`.
                //
                // All-positional behaviour (all arg_names == None) is
                // identical to the previous positional-only code, so
                // existing zero-arg and all-positional SIR ctor tests are
                // unaffected.
                //
                // Unknown named-arg (no matching param): appended as
                // __arg{i} in ordered_args (lenient; preserves existing IR
                // handling and avoids a new panic for out-of-scope case).
                let nparams = params.len();
                // param_arg[pidx] = Some(call_arg_index) when param pidx
                // is bound by a call arg; None when uncovered.
                let mut param_arg: Vec<Option<usize>> = vec![None; nparams];

                // Pass 1: assign named args to their target param slot.
                // Unknown named args (no matching param) are handled below (lenient __arg{i}).
                // Duplicate named args (same param named twice) emit a diagnostic; last-write-wins
                // as a graceful fallback so compilation can continue.
                for (call_idx, arg_name) in arg_names.iter().enumerate() {
                    if let Some(pname) = arg_name
                        && let Some(pidx) =
                            params.iter().position(|(n, _)| *n == pname.as_str())
                    {
                        if param_arg[pidx].is_some() {
                            diagnostics.push(
                                Diagnostic::error(format!(
                                    "duplicate named argument '{}' in call to '{}'; \
                                     parameter supplied more than once",
                                    pname, name
                                ))
                                .with_label(DiagnosticLabel::new(
                                    expr.span,
                                    "argument supplied more than once",
                                )),
                            );
                        }
                        param_arg[pidx] = Some(call_idx);
                    }
                }

                // Pass 2: assign positional (None) args to the next
                // uncovered declaration-order param slot.  Over-arity positional
                // args (beyond the param count) are collected into
                // `extra_positional_idxs` and appended to ordered_args below as
                // `__arg{call_idx}` — matching the lenient fallback for unknown
                // named args and preserving the pre-task-4522 IR representation.
                let mut next_slot = 0usize;
                let mut extra_positional_idxs: Vec<usize> = Vec::new();
                for (call_idx, arg_name) in arg_names.iter().enumerate() {
                    if arg_name.is_none() {
                        // Advance past any named-bound slots.
                        while next_slot < nparams && param_arg[next_slot].is_some() {
                            next_slot += 1;
                        }
                        if next_slot < nparams {
                            param_arg[next_slot] = Some(call_idx);
                            next_slot += 1;
                        } else {
                            // Over-arity positional arg: no param slot remaining.
                            // Preserve pre-task-4522 IR representation (__arg{i}).
                            extra_positional_idxs.push(call_idx);
                        }
                    }
                }

                // Build ordered_args in template param-declaration order.
                let mut ordered_args: Vec<(String, CompiledExpr)> =
                    Vec::with_capacity(compiled_args.len());
                for (pidx, (pname, _)) in params.iter().enumerate() {
                    if let Some(call_idx) = param_arg[pidx] {
                        // In the source-unit mode an `auto` argument is an
                        // unknown of the instance that wrote it.
                        let is_auto =
                            matches!(args[call_idx].kind, reify_ast::ExprKind::Auto { .. });
                        let argument = match scope.source_unit() {
                            Some(unit) if is_auto => {
                                let declared =
                                    template.value_cells.iter().find(|vc| vc.id.member == *pname);
                                let ty = declared.map_or(Type::Error, |vc| vc.cell_type.clone());
                                unit.argument_unknown(pname, ty)
                            }
                            _ => compiled_args[call_idx].clone(),
                        };
                        ordered_args.push(((*pname).to_string(), argument));
                    }
                }
                // Unknown named args (no matching param): diagnose, then keep the
                // pre-existing lenient __arg{i} fallback so the IR shape is
                // unchanged. This site's staging and severity schedule live in
                // `docs/prds/struct-ctor-field-type-conformance.md` §7 (row 11) —
                // not restated here, so a later stage flip cannot leave a stale
                // claim behind. The severity itself is read from the knob below.
                //
                // The unknown arg is diagnosed but NOT bound to a param slot: pass
                // 2 above already let a following positional take the slot the
                // typo'd name failed to claim. Pinned by
                // `unknown_named_argument_does_not_consume_a_param_slot`.
                //
                // One diagnostic per unknown named arg: a typo'd field name is a
                // per-argument author error and each needs its own span to be
                // actionable (PRD §6 C2(ii)). No type anti-cascade guard — an
                // unknown NAME is decidable without reference to any argument's
                // type, and suppressing it on a poisoned arg would hide the typo
                // behind the downstream error the typo itself often caused.
                //
                // The DIAGNOSTIC and the lenient push deliberately carry DIFFERENT
                // predicates. The push is keyed on `params` (no slot bound it, so
                // the arg still needs somewhere to go) and stays unconditional, so
                // the IR is byte-for-byte what it was before ε — ε is
                // diagnostics-only, and β's corpus survey must measure diagnostics,
                // not behaviour drift. The diagnostic is keyed on the WIDE view
                // (a), evaluated inline as `is_settable_member` below, because
                // "could this name be a member the author wrote?" is the only
                // question this message may safely answer — a false "no parameter
                // with that name" is the one failure mode this code must never
                // have.
                //
                // A named arg naming an `Auto` cell therefore compiles to the same
                // `__arg{i}` member it always did, SILENTLY — whether that cell is
                // an auto param or an auto let. Silence is leniency, not a false
                // claim, and it is the deliberate ε posture: the residual binding
                // gap (positional and named args skipping `Auto` slots into garbage
                // `__arg{i}` members) is owned by #6705, which also decides whether
                // a diagnostic is owed for it; ε cannot state a true fact about it
                // without changing the IR. Pinned by
                // `named_argument_for_an_auto_let_is_leniently_accepted`.
                for (call_idx, arg_name) in arg_names.iter().enumerate() {
                    if let Some(pname) = arg_name
                        && !params.iter().any(|(n, _)| *n == pname.as_str())
                    {
                        // View (a), evaluated inline. Deliberately NOT hoisted
                        // into a `Vec` above: this branch runs only for a named
                        // argument that already failed to bind, so a hoisted view
                        // would allocate on every well-formed structure-ctor call
                        // in the program to serve a lookup that almost never
                        // happens. The scan is O(cells) against an O(cells) `Vec`
                        // build plus an O(cells) `contains`, so the lazy form is
                        // never slower even when it does fire.
                        let is_settable_member = template.value_cells.iter().any(|vc| {
                            vc.id.member == pname.as_str()
                                && matches!(
                                    vc.kind,
                                    ValueCellKind::Param | ValueCellKind::Auto { .. }
                                )
                        });
                        if !is_settable_member {
                            diagnostics.push(
                                crate::conformance::diag_at(
                                    crate::conformance::CTOR_FIELD_CONFORMANCE_SEVERITY,
                                    format!(
                                        "E_CTOR_UNKNOWN_FIELD: unknown named argument '{}' \
                                         in call to '{}'; '{}' has no parameter with that name",
                                        pname, name, name
                                    ),
                                )
                                .with_code(DiagnosticCode::CtorUnknownField)
                                .with_label(DiagnosticLabel::new(
                                    args[call_idx].span,
                                    "unknown named argument",
                                )),
                            );
                        }
                        ordered_args.push((
                            format!("__arg{}", call_idx),
                            compiled_args[call_idx].clone(),
                        ));
                    }
                }
                // Over-arity positional args: diagnose once for the call, then keep
                // the pre-existing lenient __arg{call_idx} fallback. The `defaults`
                // computation that follows is untouched: under-arity covered by param
                // defaults stays legal, and only the SURPLUS direction is diagnosed.
                // Staging and severity schedule: PRD §7 (row 12), as above.
                //
                // Exactly ONE diagnostic per call site, not one per surplus arg:
                // arity is a call-LEVEL fact (`W("a","b","c")` against a 1-param def
                // is one mistake), matching arg_check.rs, which emits one arity
                // diagnostic per call. Anchored at the FIRST surplus arg.
                //
                // The reported `got` count is `args.len()` — the WHOLE call's arg
                // count, including any unknown named arg diagnosed above, even though
                // the fact being reported concerns surplus POSITIONALS. That is the
                // number the author can match against their own source. Pinned by
                // `unknown_named_argument_is_still_counted_in_the_arity_got_total`.
                //
                // Wording and the label text are lifted from arg_check.rs — including
                // its singular/plural rule, keyed on the EXPECTED count — so ctor
                // arity reads identically to builtin arity. Its helper fns cannot be
                // called here: all three hard-code `Diagnostic::error`, and this site
                // must emit at the ctor-conformance knob.
                //
                // The CEILING is the declared-param COUNT view (b), while the
                // SLOTS a positional can bind to still come from `params`. The two
                // views answer different questions, and this message asserts the
                // first: reporting the slot count as the declared count is exactly
                // the false-message defect view (b) exists to fix
                // (`WidgetAutoSurplus() expects at most 1 argument` on a structure
                // that visibly declares two).
                //
                // The `args.len() > declared_count` conjunct is what makes a call
                // WITHIN the declared arity silent. It is provably a no-op when the
                // template has no `Auto` cell — there `declared_count == nparams`,
                // and a non-empty `extra_positional_idxs` already implies
                // `args.len() > nparams`: if any positional overflows then all
                // `nparams` slots are filled, so `args.len() == named +
                // positionals_placed + extra >= nparams + 1`. It therefore cannot
                // suppress a pre-ε-remediation diagnostic.
                //
                // `extra_positional_idxs` itself is untouched, so the label still
                // anchors where it did. A call within the declared count that
                // nonetheless overflows the bindable slots (because `Auto` params
                // are not positionally bindable today) is deliberately NOT
                // diagnosed here — that is the binding defect owned by #6705.
                if let Some(&first_extra) = extra_positional_idxs.first()
                    && args.len() > declared_count
                {
                    let noun = if declared_count == 1 {
                        "argument"
                    } else {
                        "arguments"
                    };
                    diagnostics.push(
                        crate::conformance::diag_at(
                            crate::conformance::CTOR_FIELD_CONFORMANCE_SEVERITY,
                            format!(
                                "E_CTOR_ARITY: {}() expects at most {} {}, got {}",
                                name,
                                declared_count,
                                noun,
                                args.len()
                            ),
                        )
                        .with_code(DiagnosticCode::CtorArity)
                        .with_label(DiagnosticLabel::new(
                            args[first_extra].span,
                            "wrong number of arguments",
                        )),
                    );
                }
                // Lenient fallback: over-arity positional args appended as
                // __arg{call_idx}, matching the unknown-named-arg fallback above.
                for call_idx in extra_positional_idxs {
                    ordered_args.push((
                        format!("__arg{}", call_idx),
                        compiled_args[call_idx].clone(),
                    ));
                }

                // In the source-unit mode the made instance reads its own
                // defaults and lets from its own member table, so the caller's
                // unit holds only the arguments it wrote.
                if in_source_unit {
                    return CompiledExpr::structure_instance_ctor(
                        reify_ir::StructureTypeId(0),
                        name.clone(),
                        template.version(),
                        ordered_args,
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Some(expr.span),
                        Type::StructureRef(name.clone()),
                    );
                }
                // Compute defaults: uncovered params with a default_expr.
                let defaults: Vec<(String, CompiledExpr)> = params
                    .iter()
                    .enumerate()
                    .filter(|(pidx, _)| param_arg[*pidx].is_none())
                    .filter_map(|(_, (n, d))| d.map(|e| ((*n).to_string(), e.clone())))
                    .collect();
                let members = crate::ctor_members::ctor_template_members(template);
                return CompiledExpr::structure_instance_ctor(
                    reify_ir::StructureTypeId(0),
                    name.clone(),
                    template.version(),
                    ordered_args,
                    defaults,
                    members.lets,
                    members.geometry_lets,
                    Some(expr.span),
                    Type::StructureRef(name.clone()),
                );
            }

            match resolve_function_overload(name, &arg_types, functions) {
                OverloadResolution::Resolved(matched_fn) => {
                    // Exactly one user fn matches — emit UserFunctionCall
                    // Deprecation check: warn if the called function is @deprecated.
                    if let Some(msg) = deprecation_message(&matched_fn.annotations) {
                        emit_deprecation_warning("function", name, msg, expr.span, diagnostics);
                    }
                    let result_type =
                        match instantiate_call_return_type(matched_fn, name, &arg_types, expr.span)
                        {
                            Ok(result_type) => result_type,
                            Err(diagnostic) => return make_poison_literal(diagnostics, diagnostic),
                        };
                    build_user_function_call_expr(name, compiled_args, result_type)
                }
                OverloadResolution::Ambiguous(candidates) => {
                    // Multiple user fns match — ambiguous call
                    let candidate_sigs: Vec<String> =
                        candidates.iter().map(|f| format_fn_signature(f)).collect();
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!(
                            "ambiguous function call: {} candidates match {}({}): {}",
                            candidates.len(),
                            name,
                            arg_types
                                .iter()
                                .map(|t| format!("{}", t))
                                .collect::<Vec<_>>()
                                .join(", "),
                            candidate_sigs.join(", ")
                        ))
                        .with_label(DiagnosticLabel::new(expr.span, "ambiguous call")),
                    )
                }
                OverloadResolution::NoMatch(named_candidates) => {
                    // Before emitting an error, attempt default-padding: find the unique
                    // same-name candidate whose trailing params all have compiled defaults
                    // and whose provided-arg prefix types match exactly.
                    if let Some((padded_fn, default_exprs)) =
                        try_default_padding(&named_candidates, &arg_types)
                    {
                        // Deprecation check: mirror the Resolved arm — warn if the
                        // padded function is @deprecated.
                        if let Some(msg) = deprecation_message(&padded_fn.annotations) {
                            emit_deprecation_warning(
                                "function",
                                name,
                                msg,
                                expr.span,
                                diagnostics,
                            );
                        }
                        let result_type = match instantiate_call_return_type(
                            padded_fn, name, &arg_types, expr.span,
                        ) {
                            Ok(result_type) => result_type,
                            Err(diagnostic) => return make_poison_literal(diagnostics, diagnostic),
                        };
                        let mut padded_args = compiled_args;
                        padded_args.extend(default_exprs);
                        return build_user_function_call_expr(name, padded_args, result_type);
                    }
                    // NoMatch-arm secondary resolution (task 4118 γ, coercion
                    // site #1: param-binding). A `Selector(k)` argument coerces
                    // one-directionally to a `List<Geometry>` param (task 4117 β
                    // `type_compatible`), but `resolve_function_overload` matches
                    // by exact equality and rejected it. Retry with the β
                    // coercion (mirroring `try_default_padding` above) and, on a
                    // unique non-generic match, wrap each Selector arg in
                    // `ResolveSelector`. See esc-4118-61.
                    if let Some(matched_fn) =
                        coerce::try_selector_coerced_overload(&named_candidates, &arg_types)
                    {
                        if let Some(msg) = deprecation_message(&matched_fn.annotations) {
                            emit_deprecation_warning("function", name, msg, expr.span, diagnostics);
                        }
                        let result_type = match instantiate_call_return_type(
                            matched_fn, name, &arg_types, expr.span,
                        ) {
                            Ok(result_type) => result_type,
                            Err(diagnostic) => return make_poison_literal(diagnostics, diagnostic),
                        };
                        let coerced_args: Vec<CompiledExpr> = compiled_args
                            .into_iter()
                            .zip(matched_fn.params.iter())
                            .map(|(arg, (_, param_ty))| {
                                coerce::coerce_selector_arg(arg, param_ty)
                            })
                            .collect();
                        return build_user_function_call_expr(name, coerced_args, result_type);
                    }
                    // task 5494: the call would pad, but the callee's defaults
                    // are not compiled yet — say so, by name.
                    if let Some(diagnostic) =
                        pending_default_error(scope, name, &named_candidates, &arg_types, expr.span)
                    {
                        return make_poison_literal(diagnostics, diagnostic);
                    }
                    // User functions with this name exist, but none match — error with candidates
                    let candidate_sigs: Vec<String> = named_candidates
                        .iter()
                        .map(|f| format_fn_signature(f))
                        .collect();
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    //
                    // task 4581 / esc-4120-17: BT1↔BT6 code uniformity. When the
                    // no-match is specifically a wrong-kind Selector→Selector param
                    // mismatch, tag with SelectorKindMismatch so both the composition
                    // path (BT1, units.rs) and the param-binding path (BT6) carry the
                    // same DiagnosticCode. Message and label are unchanged.
                    //
                    // task 5476 (PRD placeholder-type-eradication-ratchet §3.3 /
                    // INV-SF-6): the GENERAL no-match — everything the 4581 predicate
                    // does not claim — carries NoMatchingOverload
                    // (E_NO_MATCHING_OVERLOAD). The selector branch above keeps
                    // priority; this only fills in the previously-untagged else.
                    // Message and label stay byte-identical in both branches, so only
                    // the code distinguishes them.
                    let base_diag = Diagnostic::error(format!(
                        "no matching overload for {}({}), candidates: {}",
                        name,
                        arg_types
                            .iter()
                            .map(|t| format!("{}", t))
                            .collect::<Vec<_>>()
                            .join(", "),
                        candidate_sigs.join(", ")
                    ))
                    .with_label(DiagnosticLabel::new(expr.span, "no matching overload"));
                    let diag = if coerce::is_selector_kind_mismatch_nomatch(
                        &named_candidates,
                        &arg_types,
                    ) {
                        base_diag.with_code(DiagnosticCode::SelectorKindMismatch)
                    } else {
                        base_diag.with_code(DiagnosticCode::NoMatchingOverload)
                    };
                    make_poison_literal(diagnostics, diag)
                }
                OverloadResolution::NoUserFunctions => {
                    // Determinacy predicate intrinsics — compiler transforms these
                    // calls into DeterminacyPredicate nodes evaluated by the engine
                    // using the snapshot's DeterminacyState for each ValueCellId.
                    //
                    // User-facing semantic contract:
                    //   determined(x)           — true iff x is fully resolved
                    //                             (state == Determined)
                    //   undetermined(x)         — true iff x has no value
                    //                             (state == Undetermined),
                    //                             regardless of constraints
                    //   constrained(x)          — true iff x is a solver variable
                    //                             (state == Auto || Provisional);
                    //                             tests solver involvement, NOT
                    //                             constraint presence
                    //   partially_determined(x) — true iff x is in solver
                    //                             intermediate state
                    //                             (state == Provisional only);
                    //                             narrowed from original spec to
                    //                             distinguish from Auto (which is
                    //                             covered by constrained())
                    //
                    // `DETERMINACY_PREDICATE_NAMES` exists so
                    // `unresolved_function::is_known_builtin` can see this
                    // vocabulary — it is the one ladder family that lives as a
                    // bare `match` here rather than as a name slice in a
                    // `*_signatures.rs` module. It is deliberately NOT consulted
                    // as a guard: the arms below already encode membership
                    // exactly, and gating on the slice would make an arm added
                    // here without a slice entry silently dead rather than
                    // merely invisible to the closed-world union.
                    let determinacy_kind = match name.as_str() {
                        "determined" => Some(DeterminacyPredicateKind::Determined),
                        "undetermined" => Some(DeterminacyPredicateKind::Undetermined),
                        "constrained" => Some(DeterminacyPredicateKind::Constrained),
                        "partially_determined" => {
                            Some(DeterminacyPredicateKind::PartiallyDetermined)
                        }
                        _ => None,
                    };

                    if let Some(kind) = determinacy_kind {
                        if !check_arg_count_exact(
                            name,
                            compiled_args.len(),
                            1,
                            expr.span,
                            diagnostics,
                        ) {
                            // Intentional non-Error fallback (task-1921): determinacy predicates
                            // return Type::Bool per the documented poison policy in this module.
                            return CompiledExpr::literal(Value::Undef, Type::Bool);
                        }

                        let arg = &compiled_args[0];
                        if let CompiledExprKind::ValueRef(cell_id) = &arg.kind {
                            return CompiledExpr::determinacy_predicate(kind, cell_id.clone());
                        } else {
                            diagnostics.push(
                                Diagnostic::error(format!(
                                    "{}() argument must be a direct cell reference, not a computed expression",
                                    name
                                ))
                                .with_label(DiagnosticLabel::new(expr.span, "expected cell reference")),
                            );
                            return CompiledExpr::literal(Value::Undef, Type::Bool);
                        }
                    }

                    // No user fn with this name — fall through to stdlib FunctionCall.
                    //
                    // **Dispatch precedence note (GHR-α / task 3603).** The stdlib
                    // geometry-query family (`is_geometry_query` arm below, names like
                    // `length` / `volume` / `area` / `contains` / `distance` / `angle` /
                    // …) is consulted ONLY in this `NoUserFunctions` arm of
                    // `resolve_function_overload`. A user-defined `fn length(...)` in
                    // scope produces an `OverloadResolution::Resolved` (or `Ambiguous`
                    // / `NoMatch`) outcome above and shadows the geometry-query arm —
                    // the user's return type wins. This shadow-by-user-fns precedence
                    // is intentional and pinned by the
                    // `user_defined_length_shadows_stdlib_geometry_query` regression
                    // test in `crates/reify-compiler/tests/harness_geometry_solver/structural_physical_spec_shape.rs`.
                    //
                    // **Internal-arm precedence (within `NoUserFunctions`).** The arms
                    // below are checked in order: `is_geometry_query_helper` →
                    // `is_geometry_kinematic_query` → `is_geometry_topology_selector` →
                    // `relation_fn_result_type` → `datum_constructor_result_type` →
                    // `is_geometry_query` → `selector_composition_result_type` (task 4119 δ)
                    // → `is_tolerancing_marker` → `is_geometry_function` →
                    // `infer_list_helper_return_type` → `is_dynamics_query` →
                    // `is_dynamics_constructor` → `is_affine_map_constructor` →
                    // `affine_map_algebra_result_type` →
                    // `is_math_typed_fn` → `is_joint_typed_fn` →
                    // `is_flexure_typed_fn` (task #5476) →
                    // `trajectory_scalar_intrinsic_result_type` (task #8119) →
                    // `registry_result_type` (the builtin-signature registry,
                    // task #6001 α — one arm replacing the former
                    // `is_analysis_typed_fn` and `is_parse_typed_fn` arms) →
                    // `fea_envelope_result_type` (#4629 W2) →
                    // `is_field_op` → `is_orientation_typed_fn` (task 5344) →
                    // `is_orientation_decomposer_fn` (tasks #6082/#6306) →
                    // first-arg fallback. Every name family above is a
                    // `BUILTIN_NAME_FAMILIES` row, and
                    // `unresolved_function::tests::builtin_name_families_are_pairwise_disjoint`
                    // pins the rows pairwise disjoint; the registry arm and the
                    // relation arm's shared verbs `angle`/`distance` are pinned
                    // disjoint from every row by
                    // `registry_rows_and_shared_verbs_are_disjoint_from_every_family`.
                    // So the ordering is unobservable unless an overlap those two
                    // tests exempt lets an earlier arm shadow a later one. Such an
                    // overlap is recorded either among the names allowlisted in
                    // `unresolved_function::tests::INTENTIONAL_OVERLAPS` or in the
                    // shared verbs' `GEOMETRY_QUERY_NAMES` exemption. There the
                    // earlier arm either hands the shapes it declines on to the
                    // later arm or wins by design, so check how the overlap is
                    // resolved before reordering its arms: `INTENTIONAL_OVERLAPS`
                    // records which applies to each of its names, and the shared
                    // verbs ride the relation arm's arity gate (noted on that
                    // arm). One worked example: `selector_composition_result_type`
                    // is arg-aware (returns None for CSG non-selector operands) so
                    // CSG `union`/`difference` still reach `is_geometry_function`.
                    //
                    // task 4118 γ — list-helper selector coercion (insertion
                    // site #2). When `single(selector)` is called, wrap the
                    // `Selector(k)` argument in `ResolveSelector` so the helper
                    // sees `List<Geometry>` and `infer_list_helper_return_type`
                    // (below) collapses `single(List<Geometry>)` → `Geometry`
                    // instead of the first-arg fallback leaving the cell typed
                    // `Selector(k)`. A no-op for every other name / non-selector
                    // arg. Shadows `compiled_args` so BOTH the result-type
                    // inference below and the emitted `FunctionCall` carry the
                    // wrapped argument. Gated on the same β `type_compatible`
                    // rule as sites #1/#3 (centralized in `coerce.rs`).
                    let compiled_args = coerce::coerce_list_helper_args(name, compiled_args);

                    // ζ (task 4493): compile-time per-arg type check for
                    // geometry topology-selector builtins.  Pure side-effect
                    // on `diagnostics`; result-type inference is unchanged
                    // (anti-cascade).  Emits ArgTypeMismatch for DEFINITE
                    // static dimension mismatches only — Type::Error (poison)
                    // and Type::TypeParam (unresolved) are silently skipped
                    // (PRD decision 6 gradualism).  Wired here — after
                    // coerce_list_helper_args so the coerced types are checked,
                    // before the result-type ladder so it remains a pure
                    // diagnostic side-effect.
                    builtin_signatures::check_builtin_arg_types(
                        name,
                        &compiled_args,
                        expr.span,
                        diagnostics,
                    );

                    // γ (task 4383): compile-time per-arg type check for the
                    // geometric-relation vocabulary — the three §3.2 policing
                    // layers (unit / kind-projection / curation). A parallel
                    // pure diagnostic side-effect to `check_builtin_arg_types`
                    // above: result-type inference is unchanged (anti-cascade),
                    // Type::Error / Type::TypeParam slots are skipped (gradualism),
                    // and the shared verbs `angle`/`distance` are policed only in
                    // their arity-3 DRIVE form (a no-op for the arity-2 query forms).
                    relation_signatures::check_relation_arg_types(
                        name,
                        &compiled_args,
                        expr.span,
                        diagnostics,
                    );

                    // Task 6249: a third diagnostic-only check, with the same
                    // contract as the two above.
                    math_signatures::check_forward_trig_arg_dimensions(
                        name,
                        &compiled_args,
                        expr.span,
                        diagnostics,
                    );
                    direction_operators::check_math_direction_operands(
                        name,
                        &compiled_args,
                        expr.span,
                        diagnostics,
                    );

                    let resolved = ResolvedFunction {
                        name: name.clone(),
                        qualified_name: format!("std::{}", name),
                    };

                    // Infer a result type — for geometry functions, use a placeholder
                    let result_type = if is_geometry_query_helper(name) {
                        // is_watertight / is_manifold / is_orientable: query helpers
                        // that return Bool. Eval-time dispatch is in
                        // `reify_eval::geometry_ops::try_eval_conformance_query`.
                        // Setting the cell type up-front avoids the first-arg
                        // (Type::Geometry) fallback that would trip
                        // `assert_value_cell_types_representable`.
                        Type::Bool
                    } else if is_geometry_kinematic_query(name) {
                        // interferes / interferes_with / min_clearance: kinematic
                        // query helpers dispatched at eval time by
                        // `reify_eval::geometry_ops::try_eval_kinematic_query`.
                        // Per-name result type (List of pair Maps, Bool, length-
                        // Scalar) is set up-front so the post-process patched
                        // `Value` matches the cell type via
                        // `value_type_kind_matches`. Falling through to the
                        // first-arg (Snapshot Map) default would mismatch.
                        kinematic_query_result_type(name)
                            .expect("is_geometry_kinematic_query implies result type")
                    } else if is_geometry_topology_selector(name) {
                        // closest_point / is_on / angle_between_surfaces: topology-
                        // selector helpers dispatched at eval time by
                        // `reify_eval::geometry_ops::try_eval_topology_selector`.
                        // Per-name result type (Point3<Length> / Bool / Angle)
                        // is set up-front so the post-process patched `Value`
                        // matches the cell type via `value_type_kind_matches`.
                        // Falling through to the first-arg default would
                        // mismatch — the first arg is a Point or a Surface, not
                        // the helper's actual return type.
                        topology_selector_result_type(name)
                            .expect("is_geometry_topology_selector implies result type")
                    } else if let Some(t) =
                        relation_signatures::relation_fn_result_type(name, &compiled_args)
                    {
                        // γ (task 4383): the geometric-relation vocabulary —
                        // coincident / on / parallel / antiparallel /
                        // perpendicular / concentric / flush / offset / tangent,
                        // plus the arity-3 DRIVE forms of `angle` / `distance`.
                        //
                        // A relation is a DOF-removal directive: it types to
                        // `Type::Relation` (distinct from Bool, no truth value)
                        // and evaluates to `Value::Undef` until ζ supplies the
                        // relate-solve (the geometry-query Phase-1 precedent — the
                        // emitted node stays a `FunctionCall`).
                        //
                        // **Placed BEFORE `is_geometry_query`** (which is name-only
                        // and would otherwise claim `angle`/`distance` at any
                        // arity): this arg-aware arm returns `Some(Relation)` for
                        // the pure names and for arity-3 `angle`/`distance`, and
                        // `None` for the arity-2 `angle`/`distance` DERIVE forms so
                        // they fall through to the geometry-query arm below
                        // (Angle / Scalar<Length>). Mirrors the arg-aware
                        // `selector_composition_result_type` fall-through idiom.
                        t
                    } else if let Some(t) =
                        datum_constructor_result_type(name, &compiled_args)
                    {
                        // η (task 4387): the construction-datum constructor
                        // vocabulary — midplane / axis_through / plane_through /
                        // frame_at, plus the arity-2 `offset(Plane, Length)`
                        // construction datum. Pure kernel-free value-algebra
                        // constructors dispatched at eval time by
                        // `reify_stdlib::geometry::eval_geometry`; each resolves
                        // to its datum codomain (Plane / Axis / Frame(3)).
                        //
                        // **Placed AFTER the relation arm** so the arity-3
                        // `offset(Plane, Plane, Length)` relation keeps
                        // `Type::Relation`: `datum_constructor_result_type`
                        // returns `Some(Plane)` for `offset` ONLY at arity 2, and
                        // the relation arm above is arity-gated to claim `offset`
                        // ONLY at arity 3, so the two overloads never collide.
                        // Without this arm the first-arg fallback mis-types — e.g.
                        // `axis_through(p, p)` → `Point3<Length>` instead of
                        // `Axis`. The four pure-η names are disjoint from every
                        // sibling family; `offset` is the sole deliberate overlap
                        // (with `RELATION_FN_NAMES`), resolved by the arity gate.
                        t
                    } else if is_geometry_query(name) {
                        // task 10037: an inline geometry query the entity's hoist
                        // left in place sits where no hoist reaches, or reads a
                        // conditionally declared name, so it would be
                        // Indeterminate in every run: refuse it. Only in the
                        // existing mode, the one whose entities run the hoist;
                        // the source-unit mode runs none, and #10611 owns what an
                        // inline geometry ctor means there. The result type is
                        // unchanged, so nothing cascades from the refusal.
                        if scope.source_unit().is_none()
                            && let Some(error) = crate::geometry_query_hoist::unhoisted_query_error(
                                name, args, functions,
                            )
                        {
                            diagnostics.push(error);
                        }
                        // volume / area / length / perimeter / centroid /
                        // bounding_box / distance / contains / intersects /
                        // geo_equiv / angle / curvature / normal: the GHR-α /
                        // PRD §1 Phase-1 geometry-query family (task 3603).
                        //
                        // curvature overload (task 4315): when the first
                        // compiled arg is an inline `faces(...)[i]` form,
                        // geometry_query_arg_aware_result_type returns
                        // Some(Matrix{2,2,Curvature}); for a curve arg,
                        // let-bound arg, or no arg it returns None and the
                        // .or_else falls through to the default Scalar<Curvature>
                        // below. All other names return None unconditionally.
                        //
                        // The per-name default table comes from
                        // `geometry_query_result_type`, which is the frozen
                        // PRD §1 table. Eval-time dispatch arrives in Phase 6
                        // (GHR-ζ); Phase 1 produces `Value::Undef` cells with
                        // the correct compile-time type so downstream
                        // user-asserted-constraint typing and trait conformance
                        // typecheck. Falling through to the first-arg default
                        // would mismatch — the first arg is a `Geometry` /
                        // `Solid` / `Surface` / `Curve` handle, not the
                        // helper's actual return type.
                        geometry_query_arg_aware_result_type(
                            name,
                            compiled_args.first(),
                        )
                        .or_else(|| geometry_query_result_type(name))
                        .expect("is_geometry_query implies result type")
                    } else if let Some(t) = selector_composition_result_type(
                        name,
                        &compiled_args,
                        expr.span,
                        diagnostics,
                    ) {
                        // task 4119 δ — selector-composition algebra
                        // (union/intersect/difference over Type::Selector operands).
                        // Enforces K1 kind-closure: emits E_SELECTOR_KIND_MISMATCH and
                        // returns Type::Selector(first_kind) on mismatch; otherwise
                        // returns Type::Selector(common_kind) for same-kind composition.
                        // Returns None for non-selector operands so CSG
                        // union/difference fall through to `is_geometry_function`.
                        t
                    } else if is_tolerancing_marker(name) {
                        // η/4480 (C3): `nominal()` — a zero-arg inert Geometry
                        // marker (eval in `reify_stdlib::tolerancing`). Typed
                        // `Geometry` so `param actual : Geometry = nominal()`
                        // type-checks; without this arm the zero-arg fallback
                        // below would type it `Real` (first-arg → none → default)
                        // and emit the "cannot infer return type of zero-arg
                        // function" warning. The marker flows nowhere — the η
                        // `measure_gdt_conformance` pass keys on an explicit
                        // `actual` binding, never this default — so the
                        // INVALID-handle sentinel is inert. Pinned disjoint from
                        // the sibling families by the units.rs marker tests, so
                        // this arm's position in the ladder is unobservable.
                        tolerancing_marker_result_type(name)
                            .expect("is_tolerancing_marker implies result type")
                    } else if is_geometry_function(name) {
                        Type::dimensionless_scalar()
                    } else if let Some(t) = infer_list_helper_return_type(name, &compiled_args) {
                        t
                    } else if is_dynamics_query(name) {
                        // body_mass_props(body, density?): RBD-β dynamics-query
                        // builtin (task 3829), dispatched at eval time by
                        // `reify_eval::dynamics_ops::try_eval_body_mass_props`
                        // (a build post-process). The result type is the
                        // `MassProperties` structure_def (std.dynamics, task
                        // 3822), set up-front so the cell typechecks; the
                        // post-process overwrites the `Value::Undef` left by the
                        // pure `eval_expr` path. Falling through to the first-arg
                        // default would mismatch — the first arg is the body (a
                        // `Solid` / structure), not a `MassProperties`. Mirrors
                        // the `is_geometry_query_helper => Type::Bool` arm.
                        Type::StructureRef("MassProperties".to_string())
                    } else if is_dynamics_constructor(name) {
                        // point_mass(mass) / mass_properties(mass, com, inertia):
                        // task-4278 dynamics-constructor builtins, dispatched at
                        // eval time by `reify_stdlib::dynamics::eval_dynamics`.
                        // The result type is `MassProperties` — set up-front so
                        // the cell typechecks. Without this arm the first-arg
                        // fallback would infer `Scalar<Mass>` for
                        // `point_mass(2.5kg)`, tripping `value_type_kind_matches`
                        // at eval time. Uniform `StructureRef("MassProperties")`
                        // result (mirrors the `is_dynamics_query` arm above).
                        // Pinned disjoint from all sibling families by
                        // `builtin_name_families_are_pairwise_disjoint`.
                        Type::StructureRef("MassProperties".to_string())
                    } else if is_affine_map_constructor(name) {
                        // affine_scale / affine_shear_* / affine_translate /
                        // affine_identity / affine_map / affine_from_transform:
                        // PRD §4.2 (task β) AffineMap constructor free-functions,
                        // dispatched at eval time by
                        // `reify_stdlib::geometry::eval_geometry`. All resolve to
                        // `Type::AffineMap(3)`; setting it up-front replaces the
                        // wrong first-arg fallback (e.g. `affine_scale(...)` → Real)
                        // and silences the zero-arg "cannot infer return type"
                        // warning for `affine_identity()`.
                        affine_map_constructor_result_type(name)
                            .expect("is_affine_map_constructor implies result type")
                    } else if let Some(t) = affine_map_algebra_result_type(
                        name,
                        compiled_args.first().map(|a| &a.result_type),
                    ) {
                        // affine_compose → AffineMap(3)
                        // affine_inverse → Option(AffineMap(3))
                        // determinant(AffineMap) → Real   (else falls through to first-arg)
                        // PRD §4.3 (task γ) algebra free-functions.
                        t
                    } else if is_math_typed_fn(name) {
                        // The math-linalg family, routed via three sibling
                        // single-source-of-truth slices in `math_signatures`:
                        //   • CONSTRUCTION (task 4179, MATH_CONSTRUCTION_NAMES):
                        //     vec / matrix / diag / identity, plus the
                        //     fixed-`n` aggregate constructors vec3 / vec2
                        //     (task 4622) and point3 / point2 (task 5344).
                        //     The four fixed-`n` names are eval twins — one
                        //     `construct_point_or_vector(args, n, is_point)`
                        //     helper serves all of them — so they share one
                        //     resolver rather than being split across families.
                        //     Typing `point3(..)` as a real `Type::Point` is
                        //     also what makes `t * origin` well-typed once the
                        //     orientation family (below) gives `transform3(..)`
                        //     a real `Type::Transform(3)`: `type_compat`'s
                        //     `(Transform(n), Point{n})` Mul rule was
                        //     previously unreachable because `point3(..)` fell
                        //     through to its first argument's `Scalar[m]`.
                        //   • OPERATION / FUNCTION (task 4182 δ,
                        //     MATH_OPERATION_NAMES): the §3 table — sqrt/abs/…,
                        //     dot/cross/normalize/magnitude/outer,
                        //     determinant/inverse/transpose/trace,
                        //     eigenvalues/complex_eigenvalues, and the complex
                        //     fns complex/real/imag/conjugate/complex_magnitude/
                        //     phase/arg.
                        //   • TRIG / TRANSCENDENTAL (task 4352,
                        //     MATH_TRANSCENDENTAL_NAMES): the §1.2 names —
                        //     sin/cos/tan → dimensionless; asin/acos/atan/atan2
                        //     → Angle; exp/log → dimensionless. Results are
                        //     arg-independent (fixed arms in math_fn_result_type,
                        //     matching eval).
                        // `math_fn_result_type` computes the per-call result type
                        // for BOTH: for constructors it recovers the return
                        // *shape* (`n`) from the COMPILED ARGUMENT STRUCTURE —
                        // list length from a `ListLiteral`, the literal value
                        // from `Literal(Value::Int)` — since `Type::List` carries
                        // no length; for operations it computes the §3 DIMENSIONAL
                        // return type from the args' quantity dimensions via the
                        // `DimensionVector` algebra (e.g. sqrt=Q^(1/2),
                        // dot=Q1·Q2, determinant=Q^N, inverse=Q⁻¹); a result
                        // exponent outside `Rational` is reported on the call.
                        // Setting `vec(...)` → `Vector{n,..}`,
                        // matrix/diag/identity → `Tensor{rank:2,n,..}`, and the
                        // operations → their Scalar/Vector/Tensor/List/Complex
                        // results up-front is load-bearing: the eval'd values are
                        // real `Value::Vector` / `Value::Tensor` / `Value::List`
                        // / `Value::Complex`, so falling through to the first-arg
                        // `List`/`Int`/matrix fallback would make the assigned
                        // cell type mismatch under `value_type_kind_matches` and
                        // raise a runtime `TypeKindMismatch` (design decision
                        // D6/D7). `math_fn_result_type` therefore NEVER returns
                        // the first-arg type — it degrades to the correct
                        // variant with a best-effort `n` when the shape is not
                        // statically determinable. Both slices are pinned disjoint
                        // from the geometry/dynamics families AND from each other
                        // (units.rs `builtin_name_families_are_pairwise_disjoint`),
                        // so this arm's position in the ladder is unobservable.
                        // NOTE: `determinant(AffineMap)` → Real is served by the
                        // earlier `affine_map_algebra_result_type` arm above, so
                        // only Tensor/Matrix determinant args reach here.
                        match math_fn_result_type(name, &compiled_args) {
                            Ok(t) => t,
                            Err(ResultDimensionOverflow) => poison_builtin_dimension_overflow(
                                diagnostics,
                                name,
                                &compiled_args,
                                expr.span,
                            ),
                        }
                    } else if is_joint_typed_fn(name) {
                        // §13 mechanism/joint constructor family (mechanism β,
                        // task 4311). Set the cell type up-front to the nominal
                        // StructureRef so the §13 tags become ENFORCED return
                        // types consumed by γ's compile-time DrivingJoint-bound
                        // check and by reify-lsp hover. Falling through to the
                        // first-arg fallback would mis-type a joint as its
                        // axis/parent arg's type (e.g. Real).
                        //
                        // Runtime: joints evaluate to Value::Map/Int/List
                        // (esc-3845-91), NOT Value::Undef — but StructureRef is
                        // a representable cell type (engine_eval.rs:122-124) and
                        // value_type_kind_matches is not enforced on let-cells,
                        // so the mismatch is safe. (Today these cells already
                        // carry the first-arg Real mismatch; StructureRef is
                        // strictly more correct.)
                        //
                        // The family is pinned disjoint from all sibling
                        // families by the units.rs disjointness test, so this
                        // arm's position in the ladder is unobservable.
                        joint_ctor_result_type(name, &compiled_args)
                    } else if is_flexure_typed_fn(name) {
                        // PRB flexure constructor family (placeholder-ratchet α,
                        // PRD docs/prds/v0_6/placeholder-type-eradication-ratchet.md
                        // §3.2, task #5476). All 13 prb_* ctors set the cell type
                        // up-front to the nominal StructureRef("FlexureJoint") so
                        // `flexure_compliance(joint: FlexureJoint)` matches a real
                        // ctor result and REJECTS every bare literal through the
                        // exact-equality overload filter (type_compat.rs).
                        //
                        // Falling through to the first-arg fallback instead
                        // mis-types a flexure joint as its first geometric
                        // argument's type — e.g. Scalar[LENGTH] from
                        // notch_radius — which is exactly the placeholder PRD §2
                        // names as the root cause: it made a bare `5mm`
                        // statically indistinguishable from a real joint.
                        //
                        // Runtime stays Value::Map (esc-3845-91): StructureRef is
                        // a representable cell type and value_type_kind_matches is
                        // not enforced on let-cells. These cells already carry the
                        // first-arg Scalar[LENGTH] mismatch today, so StructureRef
                        // is strictly more correct. PRD §7.1's rejection of the
                        // typed-joints migration is NOT reopened.
                        //
                        // Unlike the joint arm above, this family is name- AND
                        // argument-agnostic — all 13 map to the one marker type,
                        // so there is no Coupling-style args-aware branch. That
                        // is why the resolver is a ZERO-ARG `flexure_joint_type()`
                        // rather than the joint family's `(name, args)` shape:
                        // neither would be consulted, and a signature that
                        // accepts them would imply a dispatch that does not
                        // exist.
                        //
                        // The family is pinned disjoint from all sibling families
                        // by the units.rs disjointness test, so this arm's
                        // position in the ladder is unobservable. The one hard
                        // requirement is that it precede the first-arg fallback.
                        flexure_joint_type()
                    } else if let Some(t) = trajectory_scalar_intrinsic_result_type(name) {
                        // `profile_duration_at` / `peak_deviation_at` — see
                        // trajectory_signatures.rs.
                        t
                    } else if registry_owns(name)
                        && let Some(t) = registry_result_type(
                            name,
                            &compiled_args
                                .iter()
                                .map(|a| a.result_type.clone())
                                .collect::<Vec<_>>(),
                        )
                    {
                        // ── The builtin-signature registry (task #6001 α) ──────
                        //
                        // ONE arm replacing the two family arms this ladder
                        // used to carry, `is_analysis_typed_fn` (here) and
                        // `is_parse_typed_fn` (formerly ~75 lines below). Both
                        // families' signatures are now rows in
                        // `reify-builtins`, and `builtin_registry` is this
                        // crate's single entry point into that table; the
                        // answers are the ones the deleted arms gave, byte for
                        // byte, since α moves the source of truth and corrects
                        // nothing (PRD §7.3(6)).
                        //
                        // Folding parse into the analysis POSITION is
                        // unobservable: `units.rs`'s
                        // `builtin_name_families_are_pairwise_disjoint`
                        // pins every row name absent from every legacy sibling
                        // family slice, so at most one arm can ever claim a
                        // given name.
                        //
                        // `registry_owns` guards the `Vec<Type>` projection,
                        // which allocates and deep-clones every argument type
                        // on an arm reached by nearly every call in a program.
                        // It is `registry_result_type`'s own precondition, so
                        // this is a cost change, not a behaviour change —
                        // pinned by `harness_builtin_registry`'s
                        // `registry_owns_is_exactly_registry_result_type_s_precondition`.
                        // The projection itself is needed because
                        // `reify-builtins` cannot see `reify-ir` (PRD decision
                        // 3), so arg TYPES cross the boundary, not
                        // `CompiledExpr`s.
                        //
                        // The fall-through is the `registry_owns` miss: an
                        // unregistered name, an arity-overload group or a
                        // Relation row reaches the arms below exactly as
                        // before — I-REG-3's pre-ω carve-out. Past the guard,
                        // `None` would mean an `ArgAware` resolver declined;
                        // none does today, pinned by `harness_builtin_registry`'s
                        // `registry_result_type_is_total_over_every_name_registry_owns`.
                        // That failed `let Some` is where τ-numeric wires
                        // `E_BuiltinArgShape` (PRD §3 decision 5) instead of
                        // falling through silently. The call stays a
                        // `FunctionCall`: eval is untouched.
                        t
                    } else if is_fea_envelope_query(name) {
                        // FEA multi-load-case envelope builtins (task #4629 W2):
                        //   envelope_von_mises / envelope_max_principal →
                        //       Field<Point3<Length>, Scalar<PRESSURE>>
                        //   envelope_displacement_magnitude →
                        //       Field<Point3<Length>, Scalar<LENGTH>>
                        //
                        // These are eval-only, name-dispatched in
                        // `reify_stdlib::fea::eval_fea` — no `.ri` pub fn body
                        // (the stdlib convention: fea_multi_case.ri has no fn-def
                        // bodies for these; a body would compile the call to a
                        // UserFunctionCall and eval the body instead of the Rust
                        // kernel, breaking eval). The resolver provides the
                        // Field<…> compile-time type so that:
                        //   (a) `max(envelope_von_mises(results)) < yield` types
                        //       correctly (W1 max-of-Field reduction → Scalar);
                        //   (b) the W3 Field/StructureRef guard tightening stays
                        //       compile-clean for this stdlib example.
                        // Eval dispatch is unchanged (FunctionCall stays).
                        //
                        // `is_fea_envelope_query` gates on `FEA_ENVELOPE_NAMES`,
                        // which is the same set `fea_envelope_result_type` matches
                        // on — so the `expect` is infallible here.
                        // The family is pinned disjoint from all sibling families
                        // by `builtin_name_families_are_pairwise_disjoint`
                        // in `units.rs`, so arm position is unobservable.
                        fea_envelope_result_type(name).expect(
                            "is_fea_envelope_query guarantees fea_envelope_result_type is Some",
                        )
                    } else if is_field_op(name) && let Some(t) = field_op_result_type(
                        name,
                        &compiled_args
                            .iter()
                            .map(|a| a.result_type.clone())
                            .collect::<Vec<_>>(),
                    ) {
                        // std.fields α (task 4219, PRD §5.1) — field-op name family:
                        //   fn_field(Function{[D]→C})        → Field<D, C>
                        //   from_samples(List<D>,List<C>,_)  → Field<D, C>
                        //   restrict(Field<D,C>, region)     → Field<D, C>
                        //   compose(Field<B,C>, Field<A,B>)  → Field<A, C>
                        //   sample(Field<D,C>, _)            → C   (THE §5.1 FIX)
                        //   gradient / divergence / curl / laplacian
                        //                                    → Field<D, result>
                        //                                      (correct codomain)
                        //
                        // `field_op_result_type` returns `None` when arg[0] is not
                        // the expected shape (e.g. not a Field for `sample`), so
                        // mis-shaped calls fall through to the first-arg fallback
                        // unchanged — zero regression guarantee.
                        //
                        // Eval-time dispatch for sample/gradient/divergence/curl/
                        // laplacian lives in `reify-expr`; fn_field/from_samples/
                        // restrict/compose arrive in tasks β/γ/δ.  The FIELD_OP
                        // family is pinned disjoint from all sibling families
                        // (units.rs `builtin_name_families_are_pairwise_disjoint`),
                        // so this arm's position in the ladder is unobservable.
                        t
                    } else if is_orientation_typed_fn(name) {
                        // Orientation / transform / frame constructor family
                        // (task 5344) — 18 names, each with a FIXED nominal
                        // result type. Eval dispatch is name-based in
                        // reify_stdlib (orientation::eval_orientation for
                        // orient_*, geometry::eval_geometry for the
                        // frame/transform names); the call STAYS a FunctionCall.
                        //
                        // Set the cell type up-front. This REPLACES the wrong
                        // first-arg fallback below, which mistyped every call
                        // site in the family — the zero-arg members (typed Real
                        // PLUS a "cannot infer return type" warning per site, 25
                        // of them in prj/printer_v01/printer.ri) and the n-arg
                        // ones alike (orient_axis_angle silently adopted its
                        // rotation-AXIS argument's Vector{3}).
                        //
                        // Cell TYPE matches the eval VALUE KIND exactly
                        // (Type::Orientation(3) ⇄ Value::Orientation, Frame ⇄
                        // Frame, Transform ⇄ Transform), so unlike the joint
                        // StructureRef arm this needs no escape hatch. Note this
                        // makes reify_eval::value_type_kind_matches AGREE where
                        // it previously did not: eval was already producing a
                        // Value::Orientation into a cell statically typed Real.
                        //
                        // Membership and its rationale (why an explicit list and
                        // never a prefix rule; the four excluded decomposers;
                        // the frame_at exclusion; the two traps) are documented
                        // ONCE, on ORIENTATION_TYPED_FN_NAMES. The family is
                        // pinned disjoint from all sibling families by the
                        // units.rs disjointness test, so this arm's position in
                        // the ladder is unobservable.
                        orientation_typed_fn_result_type(name)
                    } else if is_orientation_decomposer_fn(name) {
                        // Orientation/transform DECOMPOSERS (tasks #6082,
                        // #6306): orient_log, orient_to_euler,
                        // orient_to_axis_angle, transform_log. The same two
                        // eval dispatchers as the producer arm above, but these
                        // return a rigid motion's COORDINATES (Vector3<Angle>,
                        // List<Angle>, and two nominal StructureRefs over a
                        // Value::Map) rather than the motion itself.
                        //
                        // This REPLACES the first-arg fallback below, whose
                        // mistyping here was SILENT: all four take arguments,
                        // so the zero-arg warning never fired. Task 5344
                        // sharpened it, since orient_log(q) then inherited q's
                        // Orientation(3). The two Map members rely on the joint
                        // arm's StructureRef cell-typing safety argument
                        // (esc-3845-91).
                        //
                        // Membership and every result-type ruling live ONCE, on
                        // ORIENTATION_DECOMPOSER_FN_NAMES. The family is pinned
                        // disjoint from every sibling (constructor family
                        // included) by
                        // `unresolved_function.rs::builtin_name_families_are_pairwise_disjoint`,
                        // so this arm's ladder position is unobservable.
                        orientation_decomposer_result_type(name)
                    } else {
                        // TERMINAL FIRST-ARG FALLBACK — the open end of the
                        // ladder. Any callee no arm above claimed is typed as
                        // its first argument (or Real when zero-arg).
                        //
                        // Task #5371 closes the WORLD here without touching the
                        // TYPING. Three outcomes, and exactly one holds of any
                        // one call; `DiagnosticCode::UnresolvedFunction` and
                        // its sibling `BuiltinArgShapeUnrecognized` carry the
                        // full account of the split and of the silent third
                        // state:
                        //
                        //   1. the name is in NO family and the module does not
                        //      declare it        -> W_UNRESOLVED_FUNCTION
                        //   2. the name IS a builtin whose arg-aware resolver
                        //      declined the shape -> W_BUILTIN_ARG_SHAPE
                        //   3. the module declares it but this body cannot yet
                        //      resolve it         -> silence
                        //
                        // Outcome 3 is why the push below asks a second
                        // question of `scope`; see
                        // `CompilationScope::declared_callable_names`.
                        //
                        // Warn-mode-first is deliberate: no corpus can break on
                        // a diagnostic alone, and the typing at every one of the
                        // three is byte-identical to the pre-#5371 answer.
                        //
                        // Durable track: docs/prds/v0_6/builtin-signature-registry.md.
                        // #5997 flips this Warning to Error behind a break-glass
                        // env knob; #6014 (registry ω) DELETES this whole
                        // fallback, the `FIRST_ARG_TYPED_NAMES` allowlist and the
                        // legacy zero-arg warning with it.
                        //
                        // ARG-SHAPE is resolved FIRST. Three ladder arms above
                        // are ARG-AWARE — `infer_list_helper_return_type`,
                        // `affine_map_algebra_result_type`, `field_op_result_type`
                        // — and return `None` when the name is theirs but the
                        // argument SHAPE is not, deliberately, to preserve
                        // anti-cascade. At this site that `None` is
                        // indistinguishable from "not my name", so the call
                        // arrived here and was typed from arg0 with no
                        // diagnostic at all: measured pre-#5371, `single(42)`
                        // and `sample(42, 7)` compiled clean as `Int`. That is
                        // a worse failure than the unknown-name case, because
                        // the user wrote a REAL builtin and got no hint its
                        // contract was missed. Reaching this arm while the name
                        // is still in one of the three families is, by
                        // construction, the "known name, declined shape"
                        // signal — those arms are the only route by which the
                        // names are claimed — which is what lets a name-only
                        // lookup diagnose an arg shape, and why
                        // `arg_shape_expectation` is sound at this site ONLY.
                        //
                        // Emitting here rather than inside the three resolvers
                        // keeps them pure `Option`-returning functions with no
                        // `&mut Vec<Diagnostic>` threaded through `units.rs` and
                        // `list_helpers.rs`.
                        let arg_shape_expected =
                            crate::unresolved_function::arg_shape_expectation(name);
                        if let Some(expected) = arg_shape_expected {
                            diagnostics.push(
                                Diagnostic::warning(format!(
                                    "builtin '{name}' does not recognise this argument shape"
                                ))
                                .with_code(DiagnosticCode::BuiltinArgShapeUnrecognized)
                                .with_label(DiagnosticLabel::new(
                                    expr.span,
                                    format!(
                                        "'{name}' expects {expected}; these arguments do not \
                                         match, so its return type was inferred from the first \
                                         argument instead"
                                    ),
                                )),
                            );
                        }

                        // `is_known_builtin` answers "is this a BUILTIN?", and
                        // answers it correctly; a user `fn` is not one. Reading
                        // its `false` as "exists nowhere" is only sound when
                        // this body's vocabulary was complete, and in a fn body
                        // it is not. That is a DIFFERENT question — "does this
                        // module declare it?" — so it is asked separately rather
                        // than by threading module state into the pure name
                        // predicate. Rationale:
                        // `CompilationScope::declared_callable_names`.
                        let known = crate::unresolved_function::is_known_builtin(name);
                        let declared_here = scope
                            .declared_callable_names
                            .is_some_and(|declared| declared.contains(name));
                        // A third route to a real callee: a function-TYPED value
                        // applied by bare name, e.g. `fn apply(f: (Real) -> Real)
                        // -> Real = f(1.0)`. `f` is an ordinary value binding, so
                        // it is in `names` and NOT in the module's declared
                        // vocabulary, and no arm above claims a call whose callee
                        // is a local of `Type::Function`. Withholding here keeps
                        // the predicate honest for the higher-order combinators
                        // the stdlib already declares (`map_or`, `map_err`),
                        // whose bodies are stubs today and so hide the route from
                        // the corpus sweep — but not from #5997's Error flip.
                        let bound_as_a_function = scope
                            .names
                            .get(name)
                            .is_some_and(|(_, ty, _)| matches!(ty, Type::Function { .. }));
                        // Mutually exclusive with the arg-shape warning above
                        // without needing a guard: all three arg-aware families
                        // contribute production slices to `is_known_builtin`'s
                        // union, so `arg_shape_expected.is_some()` implies
                        // `known`. Pinned by
                        // `mis_shaped_known_builtins_are_never_reported_unresolved`.
                        if !known && !declared_here && !bound_as_a_function {
                            diagnostics.push(
                                Diagnostic::warning(format!("unresolved function: {name}"))
                                    .with_code(DiagnosticCode::UnresolvedFunction)
                                    .with_label(DiagnosticLabel::new(
                                        expr.span,
                                        format!(
                                            "no builtin or user function named '{name}' is in scope"
                                        ),
                                    )),
                            );
                        }
                        compiled_args
                            .first()
                            .map(|a| a.result_type.clone())
                            .unwrap_or_else(|| {
                                // Zero-arg. The legacy warning is TRUE only for
                                // a name the compiler actually knows (e.g.
                                // `gravity`, a real zero-arg builtin still
                                // awaiting its registry row). For an unknown
                                // name, or for a mis-shaped call to a known one,
                                // it is noise stacked on the stronger claim
                                // already made above — one defect, one line.
                                //
                                // It is therefore SILENT for a zero-arg callee
                                // the module declares but this body cannot yet
                                // resolve, which is strictly wider than the
                                // pre-#5371 silence; `BuiltinArgShapeUnrecognized`
                                // records that widening as an explicit
                                // precondition on #5997, and
                                // `forward_referenced_sibling_emits_neither_warning`
                                // pins it in both arities.
                                //
                                // INTERIM SHAPE, not a design: #6014 (registry ω)
                                // deletes this legacy warning outright along with
                                // the fallback, and its cases become
                                // E_UnresolvedFunction.
                                if known && arg_shape_expected.is_none() {
                                    diagnostics.push(
                                        Diagnostic::warning(format!(
                                            "cannot infer return type of zero-arg function '{}', defaulting to Real",
                                            name
                                        ))
                                        .with_label(DiagnosticLabel::new(
                                            expr.span,
                                            "zero-arg function: return type inferred as Real",
                                        )),
                                    );
                                }
                                Type::dimensionless_scalar()
                            })
                    };

                    let content_hash = {
                        let mut h = ContentHash::of(&[TAG_FUNCTION_CALL])
                            .combine(ContentHash::of_str(&resolved.qualified_name));
                        for arg in &compiled_args {
                            h = h.combine(arg.content_hash);
                        }
                        h
                    };

                    CompiledExpr {
                        kind: CompiledExprKind::FunctionCall {
                            function: resolved,
                            args: compiled_args,
                        },
                        result_type,
                        content_hash,
                    }
                }
            }
        }
        reify_ast::ExprKind::MemberAccess { object, member } => {
            if let Some(type_name) = enum_access_type_name(object, enum_defs) {
                return compile_enum_access(type_name, member, expr.span, enum_defs, diagnostics);
            }
            // ── task #5385: constant-fold `<geometry-list let>.count` ──────────
            //
            // A geometry-list let (`let holes = generate(3, |i| cylinder(…))`)
            // has no ordinary evaluable value: it lowers to N sibling
            // `RealizationDecl`s, and its cell's Value is authoritative only
            // AFTER `post_process_geometry_handle_cells` regroups their handles
            // into a list. Ordinary value cells evaluate BEFORE that pass, so a
            // `MethodCall` node here would read the pre-hydration list and
            // `count`'s `any(is_undef)` guard would collapse it to `Undef` —
            // trading one silent undef for another.
            //
            // The element count is statically known by construction, so fold it
            // instead. The folded value is exactly the number of list-bound
            // realizations emitted for that let (both come from the same
            // `GeometryListShape`), so the two can never disagree.
            //
            // SHADOWING (review esc-5385-3): `geometry_list_elements` is
            // inherited verbatim by every derived scope (lambda body, quantifier
            // predicate, match arm with payload binders), each of which
            // registers its binder in `names` only. Gate the fold on the name
            // still resolving to THIS entity's list let, or a binder that
            // shadows one is silently folded to the OUTER list's length.
            //
            // BOTH SPELLINGS (review esc-5385-7). `self.holes.count` names the
            // same let as `holes.count` and is the form examples/ actually uses
            // (`self.members.count`, `self.children.count`). Folding only the
            // bare `Ident` receiver left the `self.`-qualified alias falling
            // through to the ordinary aggregation path, where it reads the
            // pre-hydration `List([Undef; n])` placeholder and yields `Undef`
            // with no diagnostic — the exact silent-undef this fold exists to
            // remove, reachable by adding four characters.
            //
            // The `self.` arm reuses the same `geometry_list_binding_is_live`
            // gate, which is deliberately CONSERVATIVE for it: inside a lambda
            // whose param shadows `holes`, `self.holes` is unambiguous but the
            // gate still declines, so the fold is skipped rather than made
            // wrong. Skipping costs an `Undef` on a path that is already
            // `Undef` today; folding through a shadowed lookup would cost a
            // silently-wrong constant.
            //
            // WIRED CONSUMERS (review esc-5385-3): this `.count` fold and the
            // `union_all` / `intersection_all` expansion in geometry_boolean.rs
            // are the ONLY reads of a geometry-list let that resolve at COMPILE
            // time. Every other use — `holes[0]`, iteration, `size(holes)`,
            // passing `holes` to a user function or list helper — compiles to
            // an ordinary value-cell expression with no diagnostic, and those
            // cells evaluate BEFORE `post_process_geometry_handle_cells`
            // regroups the sibling realization handles into the list cell, so
            // they read the pre-hydration placeholder and yield `Undef`. The
            // full CLI build/tessellate pass does recompute, so this is a
            // single-pass (`Engine::eval`) seam rather than a user-visible
            // silent undef; it is pinned by
            // `indexing_a_geometry_list_reads_the_pre_hydration_placeholder`
            // (crates/reify-eval/tests/generate_eval.rs). Closing it properly
            // is the eval-side `UndefCause`-provenance half, task #5402 —
            // deliberately NOT a compile-time rejection here, which would risk
            // refusing programs the full pipeline resolves correctly.
            // The count is read from `geometry_list_elements[name].len()` — the
            // ONE source of truth, the elements pass 1 actually unrolled and the
            // emission loop actually emits a realization for. A separately-stored
            // length was removed as a drift risk (review esc-5385-7).
            let geometry_list_count_receiver: Option<&str> = if member == "count" {
                match &object.kind {
                    reify_ast::ExprKind::Ident(list_name) => Some(list_name.as_str()),
                    reify_ast::ExprKind::MemberAccess {
                        object: receiver,
                        member: list_name,
                    } if scope.is_entity_scope
                        && matches!(
                            &receiver.kind,
                            reify_ast::ExprKind::Ident(n) if n == "self"
                        ) =>
                    {
                        Some(list_name.as_str())
                    }
                    _ => None,
                }
            } else {
                None
            };
            if let Some(list_name) = geometry_list_count_receiver
                && scope.geometry_list_binding_is_live(list_name)
                && let Some(elements) = scope.geometry_list_elements.get(list_name)
            {
                return CompiledExpr::literal(Value::Int(elements.len() as i64), Type::Int);
            }

            // The source-unit mode resolves a path before the name-directed
            // pre-pass below, which mints absolute ids.
            if let Some(unit) = scope.source_unit() {
                match source_unit_paths::compile_member_path(expr, scope, unit, diagnostics) {
                    Ok(compiled) => return compiled,
                    Err(NotAPath::ByReceiverType) => {
                        let compiled_obj = compile_expr_guarded(
                            object,
                            scope,
                            enum_defs,
                            functions,
                            diagnostics,
                            current_guard,
                            lambda_counter,
                        );
                        return member_access_by_receiver_type(
                            compiled_obj,
                            member,
                            scope,
                            expr.span,
                            diagnostics,
                        );
                    }
                    Err(NotAPath::Existing) => {}
                }
            }

            // ── compiler-type-hygiene ε1: PART A — name-directed pre-pass ───────
            //
            // Everything from here down to the `compile_expr_guarded` call that
            // builds `compiled_obj` (below) dispatches on the *AST SHAPE* of
            // `object` itself — self.member / self.<cluster>.<inner> /
            // self.sub.member / <sub>.<cluster>.<inner> / port.member /
            // <col>[i].<cluster>.<inner> / keyed[k].member / <col>[i].member /
            // <col>.count / meta.key — and runs BEFORE `compiled_obj` (and
            // therefore `compiled_obj.result_type`) exists. It is structurally
            // already a pre-pass, not part of the receiver-*type* dispatch
            // reshaped below (ε1 step-6): it is intentionally left VERBATIM.
            //
            // PART B — the type-directed dispatch on `compiled_obj.result_type`
            // — begins at the exhaustive `match` following the
            // `compile_expr_guarded` call below.
            //
            // Check if this is a `self.member` or `self.sub.member` access in entity scope.
            if scope.is_entity_scope {
                // Pattern: self.member
                if let reify_ast::ExprKind::Ident(obj_name) = &object.kind
                    && obj_name == "self"
                {
                    // self.<match-arm cluster> — task 2373.
                    //
                    // When `member` is the logical name of a `match`-block decl
                    // cluster (PRD `match-block-decls.md` §6.4), the static type
                    // is `Type::Union(arm_types)`. The synthetic ValueRef stamp
                    // `__match_arm_group_<member>` is a compile-time sentinel —
                    // no real cell is allocated; `Type::Union` is rejected by
                    // `is_representable_cell_type` so any downstream eval-time
                    // demand on this cell is a clear bug, not a silent miss.
                    //
                    // Narrowing under arm guards is handled in step-15/16 via
                    // `narrow_arms_under_guard`; for now we always return the
                    // full union (correct when `current_guard == None`, which is
                    // the common case for v0.1 surface syntax).
                    if let Some(group) = scope.resolve_match_arm_group(member.as_str()) {
                        let arm_types: Vec<Type> =
                            group.arms.iter().map(|a| a.arm_type.clone()).collect();
                        let synthetic_entity = scope.entity_name.clone();
                        let synthetic_member = format!("__match_arm_group_{}", member);
                        let group_id = ValueCellId::new(&synthetic_entity, &synthetic_member);
                        return CompiledExpr::value_ref(group_id, Type::Union(arm_types));
                    }
                    // self.sub — for single-instance subs, return a StructureRef so outer
                    // chaining works. Collection subs are excluded here and handled below
                    // via resolve_collection_sub_to_list (self.bolts ≡ bare bolts).
                    // Delegates to resolve_non_collection_sub_to_structure_ref (the shared
                    // helper also called from the bare-Ident fallback) so self.bolt ≡ bolt.
                    if scope.sub_component_types.contains_key(member.as_str())
                        && !scope.collection_sub_names.contains(member.as_str())
                    {
                        return resolve_non_collection_sub_to_structure_ref(scope, member.as_str());
                    }
                    // Collection sub accessed through self: delegate to the same helper used
                    // by the bare-ident collection-sub resolution in the Identifier arm of
                    // compile_expr_guarded.  Guarantees `self.bolts` ≡ bare `bolts`.
                    if scope.collection_sub_names.contains(member.as_str()) {
                        return resolve_collection_sub_to_list(scope, member.as_str());
                    }
                    // Resolve member from the entity scope (same as bare identifier).
                    match scope.resolve(member) {
                        Some((id, ty)) => {
                            let id = id.clone();
                            let ty = ty.clone();
                            return CompiledExpr::value_ref(id, ty);
                        }
                        None => {
                            // ── geometric-relations η: self intrinsic datums (task 4387) ──
                            //
                            // After `scope.resolve` misses (so a user-declared
                            // param/let/sub of the same name SHADOWS — design §6),
                            // an otherwise-unresolved member naming an intrinsic
                            // self-datum (origin/frame/x/y/z/xy_plane/yz_plane/
                            // zx_plane) projects the structure's own identity frame.
                            // Resolve the codomain via the η projection-table
                            // StructureRef arm and lower to the SAME `MethodCall`
                            // node shape β uses (receiver = the `__self`
                            // StructureRef ref, method = member, no args) so
                            // reify-eval's self-datum projection path dispatches it.
                            // Placed alongside STRUCTURAL_QUERY_ACCESSORS (the
                            // sibling built-in-on-self surface), before it — the two
                            // name sets are disjoint, so order is unobservable.
                            if let DatumProjectionResolution::Resolved(result_type) =
                                datum_projection_result_type(
                                    &Type::StructureRef(scope.entity_name.clone()),
                                    member.as_str(),
                                )
                            {
                                let self_ref = CompiledExpr::value_ref(
                                    ValueCellId::new(&scope.entity_name, "__self"),
                                    Type::StructureRef(scope.entity_name.clone()),
                                );
                                return CompiledExpr::method_call(
                                    self_ref,
                                    member.clone(),
                                    vec![],
                                    result_type,
                                );
                            }
                            // Structural-query accessors (task 3982, PRD §8 Phase 1).
                            //
                            // Placed here — AFTER scope.resolve fails — so user-declared
                            // params/lets/subs with the same name shadow the accessors
                            // (matches the built-in–shadowing precedent at line ~683-690).
                            //
                            // Lower to a MethodCall node using the same shape as the
                            // collection-aggregation lowering (`.count`/`.sum`, expr.rs ~2081).
                            // self_ref mirrors the bare-`self` resolution (line ~663-668).
                            // The result type `List(StructureRef(WILDCARD_STRUCTURE_KIND))`
                            // is the concrete spelling of "List<EntityRef>" — the wildcard
                            // StructureRef("Structure") already means "any structure entity".
                            // β/γ dispatch on MethodCall{method ∈ STRUCTURAL_QUERY_ACCESSORS}.
                            if STRUCTURAL_QUERY_ACCESSORS.contains(&member.as_str()) {
                                let self_ref = CompiledExpr::value_ref(
                                    ValueCellId::new(&scope.entity_name, "__self"),
                                    Type::StructureRef(scope.entity_name.clone()),
                                );
                                let elem_type =
                                    Type::StructureRef(WILDCARD_STRUCTURE_KIND.to_string());
                                let list_type = Type::List(Box::new(elem_type));
                                return CompiledExpr::method_call(
                                    self_ref,
                                    member.clone(),
                                    vec![],
                                    list_type,
                                );
                            }
                            // Anti-cascade (task-448/task-1921/task-1969): by-construction
                            // invariant — make_poison_literal pushes the diagnostic and
                            // returns the poison literal in one call.
                            return make_poison_literal(
                                diagnostics,
                                Diagnostic::error(format!("unknown member '{}' on self", member))
                                    .with_label(DiagnosticLabel::new(expr.span, "unknown member")),
                            );
                        }
                    }
                }

                // Pattern: self.<cluster>.<inner> — task 2373 step-12.
                //
                // Cluster-aware nested MemberAccess: when `<cluster>` is a registered
                // match-arm decl group, we walk each arm's child template members and
                // either return the common-field type (when every arm exposes <inner>
                // with the same type) or fall through. This branch must precede the
                // generic `self.<sub>.<member>` branch below because the pre-pass
                // also registers each arm's sub.name in `sub_component_types` (last
                // arm wins) — without an early intercept the merged-map path would
                // mask per-arm differences. Step-14 extends this branch with
                // diagnostics for arms missing the field.
                if let reify_ast::ExprKind::MemberAccess {
                    object: inner_obj,
                    member: group_name,
                } = &object.kind
                    && let reify_ast::ExprKind::Ident(self_name) = &inner_obj.kind
                    && self_name == "self"
                    && scope.resolve_match_arm_group(group_name.as_str()).is_some()
                {
                    // Deduplicated call (task 2869): coerce Option<&Vec<ArmMemberMap>> to
                    // &[ArmMemberMap] so the helper's existing empty-slice guard (task
                    // 2373 step-22) fires for both the None and Some(empty) cases. The
                    // helper is the single source of truth for the empty-per_arm
                    // diagnostic at both inner and external call sites.
                    let per_arm: &[ArmMemberMap] = scope
                        .match_arm_group_arm_member_types
                        .get(group_name.as_str())
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    return resolve_cluster_inner_member(
                        per_arm,
                        member,
                        &scope.entity_name,
                        group_name,
                        None,
                        expr.span,
                        diagnostics,
                    );
                }

                // Pattern: self.sub.member (object is MemberAccess { Ident("self"), sub_name }).
                // Single match; branches internally on whether sub_name is a collection sub.
                // Invariant: collection_sub_names ⊆ sub_component_types.keys(), so the outer
                // sub_component_types guard is sufficient to cover both branches.
                if let reify_ast::ExprKind::MemberAccess {
                    object: inner_obj,
                    member: sub_name,
                } = &object.kind
                    && let reify_ast::ExprKind::Ident(self_name) = &inner_obj.kind
                    && self_name == "self"
                    && scope.sub_component_types.contains_key(sub_name.as_str())
                {
                    if scope.collection_sub_names.contains(sub_name.as_str()) {
                        // Error: collection sub member accessed directly through self.
                        // Aggregation members (count/sum/keys/values) should use bare sub
                        // access, not indexed access — emit a distinct recommendation.
                        // For members that don't exist on the sub type at all, emit a
                        // generic "unknown member" error rather than suggesting indexed
                        // access to a field that doesn't exist.
                        if COLLECTION_AGGREGATION_MEMBERS.contains(&member.as_str()) {
                            diagnostics.push(
                                Diagnostic::error(format!(
                                    "cannot access aggregation '{}' of collection sub '{}' through self; \
                                     use `{}.{}` directly",
                                    member, sub_name, sub_name, member
                                ))
                                .with_label(DiagnosticLabel::new(
                                    expr.span,
                                    "collection sub aggregation: drop `self.`",
                                )),
                            );
                        } else if scope
                            .sub_member_types
                            .get(sub_name.as_str())
                            .is_some_and(|m| m.contains_key(member.as_str()))
                        {
                            // Known struct member — recommend indexed access.
                            diagnostics.push(
                                Diagnostic::error(format!(
                                    "cannot access member '{}' of collection sub '{}' directly through self; \
                                     use `{}[i].{}` for a specific instance",
                                    member, sub_name, sub_name, member
                                ))
                                .with_label(DiagnosticLabel::new(
                                    expr.span,
                                    "collection sub member requires indexing",
                                )),
                            );
                        } else if let Some(e) = try_emit_cross_sub_geometry(
                            scope,
                            sub_name,
                            member,
                            expr.span,
                            diagnostics,
                        ) {
                            // Member is a geometry realization — specific cross-sub
                            // diagnostic emitted (task-3397). Type::Error prevents cascade.
                            return e;
                        } else {
                            // Member doesn't exist on the element type at all — don't suggest
                            // indexing a field that isn't there.
                            diagnostics.push(
                                Diagnostic::error(format!(
                                    "unknown member '{}' on collection sub '{}'",
                                    member, sub_name
                                ))
                                .with_label(DiagnosticLabel::new(expr.span, "unknown member")),
                            );
                        }
                        // Determine the fallback type to suppress cascading type-mismatch
                        // diagnostics in downstream expressions.
                        //
                        // Known aggregation members (count/sum/keys/values) are NOT in
                        // sub_member_types (they're methods, not struct fields); infer their
                        // concrete types the same way the general method-call path does.
                        //
                        // For any *unknown* member, the diagnostic above already captures the
                        // root cause.  We must NOT fall back to Type::dimensionless_scalar() here: doing so lets
                        // downstream BinOp consumers see `Real + Real = Real` and swallow the
                        // error, defeating the Type::Error anti-cascade policy described in
                        // the `make_poison_literal` doc-block in this module and the
                        // `infer_binop_type` Type::Error short-circuit in type_compat.rs.
                        // `unwrap_or(Type::Error)` ensures the literal carries the poison
                        // sentinel so `infer_binop_type` short-circuits correctly.
                        let fallback_type = match member.as_str() {
                            // G-allow: `count`/`sum`/`keys`/`values` are
                            // COLLECTION_AGGREGATION_MEMBERS — the diagnostic at lines
                            // 1272–1282 ("cannot access aggregation through self") already
                            // captures the root cause.  Returning the known concrete type
                            // (Int for count, Real for sum/keys/values) avoids spurious
                            // downstream type-mismatch diagnostics: the user knows the
                            // intended return type of the aggregation method they typed, so
                            // any downstream check against that concrete type is not cascade
                            // (plan design decision #2, task 3639 review).
                            "count" => Type::Int,
                            "sum" | "keys" | "values" => Type::dimensionless_scalar(),
                            _ => scope
                                .sub_member_types
                                .get(sub_name.as_str())
                                .and_then(|m| m.get(member.as_str()))
                                .cloned()
                                // G-allow: Type::Error is intentional here — unknown member on a
                                // collection sub is an unrecoverable error; poison the literal so
                                // downstream consumers short-circuit (task 3639 review).
                                .unwrap_or(Type::Error),
                        };
                        return CompiledExpr::literal(Value::Undef, fallback_type);
                    }
                    // Non-collection sub: resolve member type from sub_member_types.
                    let member_type = match scope
                        .sub_member_types
                        .get(sub_name.as_str())
                        .and_then(|m| m.get(member.as_str()))
                        .cloned()
                    {
                        Some(ty) => ty,
                        None => {
                            // Cross-sub geometry working path (task 3441):
                            // when `member` is a geometry realisation on the
                            // non-collection sub's child template, return a
                            // value-ref CompiledExpr stamped with the same
                            // `<entity>.<sub>` scope used for scalar cross-sub
                            // access (line 1317 below).  The eval side
                            // (engine_build.rs) populates the matching
                            // compound-key `named_steps["<sub>.<member>"]`
                            // entry, and the parallel `GeomRef::Sub` produced
                            // by `geometry_operand.rs::try_resolve_cross_sub_geom_ref`
                            // resolves through it.
                            if let Some(e) =
                                try_resolve_cross_sub_geometry_value_ref(scope, sub_name, member)
                            {
                                return e;
                            }
                            // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                            return make_poison_literal(
                                diagnostics,
                                Diagnostic::error(format!(
                                    "unknown member '{}' on sub '{}'",
                                    member, sub_name
                                ))
                                .with_label(DiagnosticLabel::new(expr.span, "unknown member")),
                            );
                        }
                    };
                    let scoped_entity = format!("{}.{}", scope.entity_name, sub_name);
                    let scoped_id = ValueCellId::new(&scoped_entity, member);
                    return CompiledExpr::value_ref(scoped_id, member_type);
                }

                // Pattern: <sub>.<cluster>.<inner> — task 2373 step-18.
                //
                // External-scope cluster access: when `<sub>` is a sub of the
                // current entity AND `<cluster>` is a match-arm cluster on the
                // sub's child structure, look up `<inner>` in each arm's child
                // template per the per-arm member maps populated in the entity.rs
                // Sub pre-pass. Step-20 extends this branch with missing-arm
                // diagnostics.
                //
                // Suggestion 5 from review: explicitly skip collection subs
                // here. `bolts.head.X` on a `bolts: List<Bolt>` collection sub
                // must be written as `bolts[i].head.X`; the indexed-access
                // branch below handles the per-instance shape. Without this
                // guard, the cluster-aware path would synthesize a non-list
                // result type and bypass the collection semantics enforced
                // for non-cluster `<sub>.<member>` access.
                if let reify_ast::ExprKind::MemberAccess {
                    object: inner_obj,
                    member: group_name,
                } = &object.kind
                    && let reify_ast::ExprKind::Ident(sub_name) = &inner_obj.kind
                    && !scope.collection_sub_names.contains(sub_name.as_str())
                    && let Some(clusters) = scope.sub_match_arm_groups.get(sub_name.as_str())
                    && let Some((_group, per_arm)) =
                        clusters.iter().find(|(g, _)| &g.name == group_name)
                {
                    let scoped_entity = format!("{}.{}", scope.entity_name, sub_name);
                    return resolve_cluster_inner_member(
                        per_arm,
                        member,
                        &scoped_entity,
                        group_name,
                        Some(sub_name),
                        expr.span,
                        diagnostics,
                    );
                }
            }

            // Check if this is a port member access (port_name.member_name)
            if let reify_ast::ExprKind::Ident(name) = &object.kind
                && scope.port_names.contains(name.as_str())
            {
                let composite_key = format!("{}.{}", name, member);
                if let Some((id, ty)) = scope.resolve(&composite_key) {
                    let id = id.clone();
                    let ty = ty.clone();
                    return CompiledExpr::value_ref(id, ty);
                } else {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!("port '{}' has no member '{}'", name, member))
                            .with_label(DiagnosticLabel::new(expr.span, "unknown port member")),
                    );
                }
            }

            // Pattern: <sub>.<port>.<member> — priv port-member access.
            // `h.secret.main` where the receiver is a (non-collection)
            // sub-component (external access, task #5171) OR a function-body
            // param/local typed as a structure (via `receiver_structure_name`'s
            // `scope.resolve` fallback), and `secret` is a port declared on that
            // receiver structure's template. Must fire BEFORE the
            // inner `h.secret` MemberAccess is compiled through the normal
            // path: ports are absent from `value_cells`, so `h.secret`
            // alone resolves to a non-`StructureRef` receiver
            // (`dimensionless_scalar()`), meaning the outer `.main` would
            // never reach the `Type::StructureRef` member-access block's
            // E_PRIV_MEMBER_ACCESS check (~expr.rs:6511). Mirrors the
            // AST-pattern-matching style (name-keyed lookup, no recursive
            // `compile_expr_guarded` on `object`) of the cluster (~3957)
            // and keyed-sub (~4012) branches below.
            //
            // Only DETECTS and poisons the *priv* case; a non-priv port
            // member keeps falling through unchanged to today's generic
            // "member access not yet supported" diagnostic — full nested
            // port-member resolution is a separate, pre-existing gap this
            // task does not close. `sub_name != "self"` is load-bearing now
            // that `receiver_structure_name` also resolves the receiver via
            // `scope.resolve`: inside an assoc fn, `self` resolves to the
            // enclosing `StructureRef`, so without this guard an internal
            // `self.secret.main` access would be gated. It keeps the
            // internal/external boundary explicit — internal access (bare
            // `port.member`, handled just above, and `self.<port>.<member>`)
            // must never be gated here.
            //
            // Ordering invariant: this branch sits between the cluster
            // branch (above) and the keyed-sub branch (below), so it is
            // only safe to fire on genuinely priv port-member accesses.
            // That holds because `port_member_is_priv` returns `true` only
            // when `structure_name`'s template has a REAL port named
            // `port_name` with a private composite member cell — it cannot
            // return `true` for a name that is actually a cluster group or
            // keyed-sub key, so this branch cannot mis-claim those accesses
            // even if `port_name` happens to collide with one on the same
            // sub. If a future template representation ever let a single
            // name denote both a port and a cluster/keyed-sub, this
            // ordering would need re-examination.
            if let reify_ast::ExprKind::MemberAccess {
                object: inner_obj,
                member: port_name,
            } = &object.kind
                && let reify_ast::ExprKind::Ident(sub_name) = &inner_obj.kind
                && sub_name != "self"
                && !scope.collection_sub_names.contains(sub_name.as_str())
                && let Some(structure_name) = receiver_structure_name(scope, sub_name)
                && let Some(registry) = scope.template_registry
                && let Some(template) = registry.get(structure_name.as_str())
                && port_member_is_priv(template, port_name, member)
            {
                return make_poison_literal(
                    diagnostics,
                    Diagnostic::error(format!(
                        "E_PRIV_MEMBER_ACCESS: member '{member}' of structure '{structure_name}' is private"
                    ))
                    .with_label(DiagnosticLabel::new(
                        expr.span,
                        "private member accessed here",
                    ))
                    .with_code(DiagnosticCode::PrivMemberAccess),
                );
            }

            // Pattern: <col_sub>[i].<cluster>.<inner> — task 2871.
            //
            // Cluster-aware lookup for collection subs accessed via literal index.
            // Detects the deep three-level pattern:
            //   OUTER: MemberAccess { object: M2, member: inner }
            //     M2: MemberAccess { object: IndexAccess(Ident(col_sub), idx), member: cluster }
            //
            // This branch MUST fire before the OUTER MemberAccess falls into
            // `compile_obj` at line ~1349. Once M2 is compiled through the regular
            // indexed-access branch the merged-map type is already baked in; per-arm
            // distinction is unrecoverable from there. Placing the branch here (before
            // the regular indexed-access branch) keeps it at the OUTER MemberAccess
            // level where the shape is still recognizable.
            //
            // For literal integer index `i`, builds
            //   scoped_entity = "<entity>.<col_sub>[<i>]"
            // and dispatches to `resolve_cluster_inner_member` (same helper used by
            // the self-cluster path and the external-sub-cluster path) to handle:
            //   - all arms have `inner` with same type → ValueRef of that type
            //   - all arms have `inner` with divergent types → poison + diagnostic
            //   - some arms missing `inner` → poison + diagnostic
            //
            // For non-literal index: falls through to the regular indexed-access
            // branch below (produces today's behavior; a follow-up task can extend).
            // Cross-reference: scope.sub_match_arm_groups is populated for collection
            // subs in entity.rs:778–810 (the insert fires before the is_collection
            // check at entity.rs:813, so no change needed there).
            if let reify_ast::ExprKind::MemberAccess {
                object: inner_obj,
                member: group_name,
            } = &object.kind
                && let reify_ast::ExprKind::IndexAccess {
                    object: idx_obj,
                    index,
                } = &inner_obj.kind
                && let reify_ast::ExprKind::Ident(col_sub_name) = &idx_obj.kind
                && scope.collection_sub_names.contains(col_sub_name.as_str())
                && let Some(clusters) = scope.sub_match_arm_groups.get(col_sub_name.as_str())
                && let Some((_group, per_arm)) =
                    clusters.iter().find(|(g, _)| &g.name == group_name)
                && let reify_ast::ExprKind::NumberLiteral { value: n, .. } = &index.kind
            {
                if !n.is_finite() || *n >= i64::MAX as f64 {
                    // Out-of-range or non-finite index in a cluster-routing pattern:
                    // emit the diagnostic directly rather than falling through.
                    // Fall-through would skip the next block (it guards on
                    // `object.kind == IndexAccess`, but here `object.kind` is
                    // `MemberAccess`) and reach `compile_expr_guarded`, which
                    // recurses on `col[i].<cluster>` and emits a misleading
                    // "unknown member '<cluster>' on collection sub" error.
                    // `>= i64::MAX as f64` (not `>`) is required: i64::MAX rounds
                    // UP to 2^63 in f64, so `n = 2^63` satisfies
                    // `n > i64::MAX as f64 == false` and would silently saturate.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error("collection index is out of range or non-finite")
                            .with_label(DiagnosticLabel::new(expr.span, "invalid index")),
                    );
                } else if n.fract() != 0.0 || *n < 0.0 {
                    // Fractional or negative: fall through for a consistent error.
                } else {
                    let i = *n as i64;
                    let scoped_entity = format!("{}.{}[{}]", scope.entity_name, col_sub_name, i);
                    return resolve_cluster_inner_member(
                        per_arm,
                        member,
                        &scoped_entity,
                        group_name,
                        Some(col_sub_name),
                        expr.span,
                        diagnostics,
                    );
                }
                // Non-literal index or fractional/negative: the guards above
                // short-circuit so control falls through to the indexed-access branch.
            }

            // Keyed sub member access: `keyed_sub["key"].member` (task 3931 γ).
            // Parallel to the positional collection branch below, but gated on
            // `keyed_sub_keys` (keyed subs are absent from collection_sub_names)
            // and addressed by a string-literal key via `MemberKey::path_segment`
            // so the scoped entity matches the eval/graph elaboration byte-for-byte.
            if let reify_ast::ExprKind::IndexAccess {
                object: idx_obj,
                index,
            } = &object.kind
                && let reify_ast::ExprKind::Ident(sub_name) = &idx_obj.kind
                && let Some(keys) = scope.keyed_sub_keys.get(sub_name.as_str())
            {
                // Resolve the accessed member's static type (shared across the
                // present/missing-key arms for an actionable Undef poison).
                let member_type = scope
                    .sub_member_types
                    .get(sub_name.as_str())
                    .and_then(|m| m.get(member.as_str()))
                    .cloned();
                if let reify_ast::ExprKind::StringLiteral(key) = &index.kind {
                    if keys.contains(key.as_str()) {
                        let member_type = match member_type {
                            Some(ty) => ty,
                            None => {
                                return make_poison_literal(
                                    diagnostics,
                                    Diagnostic::error(format!(
                                        "unknown member '{}' on keyed sub '{}'",
                                        member, sub_name
                                    ))
                                    .with_label(DiagnosticLabel::new(expr.span, "unknown member")),
                                );
                            }
                        };
                        let key_seg = reify_ir::MemberKey::new(key.as_str()).path_segment(sub_name);
                        let scoped_entity = format!("{}.{}", scope.entity_name, key_seg);
                        let scoped_id = ValueCellId::new(&scoped_entity, member);
                        return CompiledExpr::value_ref(scoped_id, member_type);
                    }
                    // Missing literal key (task 3931 γ, spec §3.4): named compile
                    // diagnostic + Undef-resolving access (a clean eval-graph
                    // failure, never a panic). Type::Error when the member type is
                    // unknown so no downstream type-mismatch cascade follows.
                    return keyed_missing_key_poison(
                        diagnostics,
                        sub_name,
                        key,
                        expr.span,
                        member_type.unwrap_or(Type::Error),
                    );
                }
                // Non-literal (computed) keyed index: unsupported in v1 (PRD §6).
                return keyed_computed_index_poison(
                    diagnostics,
                    sub_name,
                    expr.span,
                    member_type.unwrap_or(Type::Error),
                );
            }

            // Check if this is an indexed collection member access: collection[i].member
            if let reify_ast::ExprKind::IndexAccess {
                object: idx_obj,
                index,
            } = &object.kind
                && let reify_ast::ExprKind::Ident(name) = &idx_obj.kind
                && scope.collection_sub_names.contains(name.as_str())
            {
                // GHR-γ (task 3605): check geometry realization members BEFORE
                // sub_member_types — geometry params now have ValueCellDecls and
                // appear in sub_member_types, but collection-sub geometry access
                // is not yet supported in v0.1 regardless.  Checking here ensures
                // the geometry-specific diagnostic fires even for Solid params.
                if let Some(e) =
                    try_emit_cross_sub_geometry(scope, name, member, expr.span, diagnostics)
                {
                    return e;
                }
                // Resolve member type from pre-populated sub_member_types
                let member_type = match scope
                    .sub_member_types
                    .get(name.as_str())
                    .and_then(|m| m.get(member.as_str()))
                    .cloned()
                {
                    Some(ty) => ty,
                    None => {
                        // Anti-cascade (task-448/task-1921): return poison early rather than
                        // synthesising a dangling ValueRef to a non-existent cell.
                        return make_poison_literal(
                            diagnostics,
                            Diagnostic::error(format!(
                                "unknown member '{}' on collection sub '{}'",
                                member, name
                            ))
                            .with_label(DiagnosticLabel::new(expr.span, "unknown member")),
                        );
                    }
                };

                // For literal integer index, resolve directly to a scoped ValueRef
                if let reify_ast::ExprKind::NumberLiteral { value: n, .. } = &index.kind {
                    // Task 3045: guard non-finite / out-of-representable-range values first.
                    // `*n as i64` silently saturates to i64::MAX for inputs like 1e20 or
                    // any finite float ≥ 2^63, producing a bogus scoped ValueRef with no
                    // diagnostic.  `>= i64::MAX as f64` uses `>=` because i64::MAX rounds
                    // UP to the f64 value 2^63 (not representable exactly), so the
                    // boundary must be included.  `!n.is_finite()` catches NaN and ±∞
                    // before the `>=` comparison (NaN comparisons are always false).
                    if !n.is_finite() || *n >= i64::MAX as f64 {
                        return make_poison_literal(
                            diagnostics,
                            Diagnostic::error("collection index is out of range or non-finite")
                                .with_label(DiagnosticLabel::new(expr.span, "invalid index")),
                        );
                    }
                    if n.fract() != 0.0 || *n < 0.0 {
                        // Anti-cascade (task-1921): use make_poison_literal (Type::Error)
                        // rather than Value::Undef typed as member_type. A fractional or
                        // negative index means the index expression is fundamentally invalid;
                        // returning member_type would let downstream type-checks see a
                        // "well-typed" hole and potentially emit cascade diagnostics.
                        return make_poison_literal(
                            diagnostics,
                            Diagnostic::error(
                                "collection index must be a non-negative integer literal",
                            )
                            .with_label(DiagnosticLabel::new(expr.span, "invalid index")),
                        );
                    }
                    let i = *n as i64;
                    let scoped_entity = format!("{}.{}[{}]", scope.entity_name, name, i);
                    let scoped_id = ValueCellId::new(&scoped_entity, member);
                    return CompiledExpr::value_ref(scoped_id, member_type);
                }
                // For non-literal index, compile as IndexAccess into a per-member synthetic list.
                // The eval engine creates __list_{name}__{member} cells that gather each
                // instance's member value into a List, so indexing gives the right value.
                let list_member = format!("__list_{}__{}", name, member);
                let list_id = ValueCellId::new(&scope.entity_name, &list_member);
                let collection_ref =
                    CompiledExpr::value_ref(list_id, Type::List(Box::new(member_type.clone())));
                diagnostics.push(
                    Diagnostic::info(format!(
                        "dynamic collection index: {}[<expr>].{} — result depends on runtime list assembly",
                        name, member
                    ))
                );
                let compiled_idx = compile_expr_guarded(
                    index,
                    scope,
                    enum_defs,
                    functions,
                    diagnostics,
                    current_guard,
                    lambda_counter,
                );
                return CompiledExpr::index_access(collection_ref, compiled_idx, member_type);
            }

            // Check if this is a collection sub member access: collection.count
            if let reify_ast::ExprKind::Ident(name) = &object.kind
                && scope.collection_sub_names.contains(name.as_str())
                && member == "count"
            {
                // Resolve to the synthetic __count_ cell
                let count_member = format!("__count_{}", name);
                let count_id = ValueCellId::new(&scope.entity_name, &count_member);
                return CompiledExpr::value_ref(count_id, Type::Int);
            }

            // Check if this is a meta block access: meta.key
            if let reify_ast::ExprKind::Ident(name) = &object.kind
                && name == "meta"
            {
                if !scope.has_meta_block {
                    diagnostics.push(
                        Diagnostic::error("entity has no meta block".to_string())
                            .with_label(DiagnosticLabel::new(expr.span, "no meta block")),
                    );
                    return CompiledExpr::literal(Value::Undef, Type::String);
                }
                if scope.meta_entries.contains_key(member.as_str()) {
                    return CompiledExpr::meta_access(scope.entity_name.clone(), member.clone());
                } else {
                    diagnostics.push(
                        Diagnostic::error(format!("meta block has no key: {}", member))
                            .with_label(DiagnosticLabel::new(expr.span, "unknown meta key")),
                    );
                    return CompiledExpr::literal(Value::Undef, Type::String);
                }
            }

            // For non-port member access, check if it's a known collection method
            let compiled_obj = compile_expr_guarded(
                object,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );

            member_access_by_receiver_type(compiled_obj, member, scope, expr.span, diagnostics)
        }
        reify_ast::ExprKind::ListLiteral(elements) => {
            // Classify engagement once: derive child_expected (pushed into each child)
            // and empty_resolved (the expected elem type for the empty-fallback, if engaged).
            // Both branches share a single element-compilation loop; only the empty-literal
            // fallback differs (resolved-expected with no warning vs warn+default).
            let engagement = list_engagement(expected_type);
            let kind_mismatch = matches!(engagement, Engagement::KindMismatch);
            let (child_expected, empty_resolved): (Option<&Type>, Option<&Type>) =
                match engagement {
                    Engagement::Resolve(expected_elem) => (Some(expected_elem), Some(expected_elem)),
                    // KindMismatch: emit CollectionLiteralKindMismatch error below; no
                    // child propagation and no empty-literal warning (β/δ).
                    // NotEngaged: preserve existing default behaviour (§5.5 non-regression).
                    Engagement::KindMismatch | Engagement::NotEngaged => (None, None),
                };
            if kind_mismatch {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "list literal cannot satisfy annotation `{}`",
                        expected_type.expect("KindMismatch ⇒ expected_type is Some"),
                    ))
                    .with_code(DiagnosticCode::CollectionLiteralKindMismatch)
                    .with_label(DiagnosticLabel::new(expr.span, "list literal here")),
                );
            }
            let compiled_elems: Vec<CompiledExpr> = elements
                .iter()
                .map(|e| {
                    compile_expr_guarded_with_expected(
                        e,
                        scope,
                        enum_defs,
                        functions,
                        diagnostics,
                        current_guard,
                        lambda_counter,
                        child_expected,
                    )
                })
                .collect();
            // Infer element type from first element; branch only on empty-literal fallback.
            let elem_type = compiled_elems
                .first()
                .map(|e| e.result_type.clone())
                .unwrap_or_else(|| {
                    if let Some(expected_elem) = empty_resolved {
                        expected_elem.clone() // engaged: resolved to expected, no warning
                    } else if kind_mismatch {
                        // Error already emitted above; default silently (no double-fire).
                        Type::dimensionless_scalar()
                    } else {
                        diagnostics.push(
                            Diagnostic::warning(
                                "cannot infer element type of empty list literal, defaulting to Real",
                            )
                            .with_label(DiagnosticLabel::new(expr.span, "empty list")),
                        );
                        Type::dimensionless_scalar()
                    }
                });
            CompiledExpr::list_literal(compiled_elems, Type::List(Box::new(elem_type)))
        }
        reify_ast::ExprKind::SetLiteral(elements) => {
            // Same pattern as ListLiteral: classify once, compile once, branch only
            // on the empty-literal fallback.
            let engagement = set_engagement(expected_type);
            let kind_mismatch = matches!(engagement, Engagement::KindMismatch);
            let (child_expected, empty_resolved): (Option<&Type>, Option<&Type>) =
                match engagement {
                    Engagement::Resolve(expected_elem) => (Some(expected_elem), Some(expected_elem)),
                    // KindMismatch: emit CollectionLiteralKindMismatch error below; no
                    // child propagation and no empty-literal warning (β/δ).
                    // NotEngaged: preserve existing default behaviour (§5.5 non-regression).
                    Engagement::KindMismatch | Engagement::NotEngaged => (None, None),
                };
            if kind_mismatch {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "set literal cannot satisfy annotation `{}`",
                        expected_type.expect("KindMismatch ⇒ expected_type is Some"),
                    ))
                    .with_code(DiagnosticCode::CollectionLiteralKindMismatch)
                    .with_label(DiagnosticLabel::new(expr.span, "set literal here")),
                );
            }
            let compiled_elems: Vec<CompiledExpr> = elements
                .iter()
                .map(|e| {
                    compile_expr_guarded_with_expected(
                        e,
                        scope,
                        enum_defs,
                        functions,
                        diagnostics,
                        current_guard,
                        lambda_counter,
                        child_expected,
                    )
                })
                .collect();
            let elem_type = compiled_elems
                .first()
                .map(|e| e.result_type.clone())
                .unwrap_or_else(|| {
                    if let Some(expected_elem) = empty_resolved {
                        expected_elem.clone() // engaged: resolved to expected, no warning
                    } else if kind_mismatch {
                        // Error already emitted above; default silently (no double-fire).
                        Type::dimensionless_scalar()
                    } else {
                        diagnostics.push(
                            Diagnostic::warning(
                                "cannot infer element type of empty set literal, defaulting to Real",
                            )
                            .with_label(DiagnosticLabel::new(expr.span, "empty set")),
                        );
                        Type::dimensionless_scalar()
                    }
                });
            CompiledExpr::set_literal(compiled_elems, Type::Set(Box::new(elem_type)))
        }
        reify_ast::ExprKind::MapLiteral(entries) => {
            // Classify engagement once: derive per-role child expected types and the
            // empty_resolved pair for the fallback. Single shared entry-compilation
            // loop; only the empty-literal fallback branches.
            let engagement = map_engagement(expected_type);
            let kind_mismatch = matches!(engagement, Engagement::KindMismatch);
            let (key_expected, val_expected, empty_resolved): (
                Option<&Type>,
                Option<&Type>,
                Option<(&Type, &Type)>,
            ) = match engagement {
                Engagement::Resolve((expected_key, expected_val)) => {
                    (Some(expected_key), Some(expected_val), Some((expected_key, expected_val)))
                }
                // KindMismatch: emit CollectionLiteralKindMismatch error below; no
                // child propagation and no empty-literal warning (β/δ).
                // NotEngaged: preserve existing default behaviour (§5.5 non-regression).
                Engagement::KindMismatch | Engagement::NotEngaged => (None, None, None),
            };
            if kind_mismatch {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "map literal cannot satisfy annotation `{}`",
                        expected_type.expect("KindMismatch ⇒ expected_type is Some"),
                    ))
                    .with_code(DiagnosticCode::CollectionLiteralKindMismatch)
                    .with_label(DiagnosticLabel::new(expr.span, "map literal here")),
                );
            }
            let compiled_entries: Vec<(CompiledExpr, CompiledExpr)> = entries
                .iter()
                .map(|(k, v)| {
                    let ck = compile_expr_guarded_with_expected(
                        k,
                        scope,
                        enum_defs,
                        functions,
                        diagnostics,
                        current_guard,
                        lambda_counter,
                        key_expected,
                    );
                    let cv = compile_expr_guarded_with_expected(
                        v,
                        scope,
                        enum_defs,
                        functions,
                        diagnostics,
                        current_guard,
                        lambda_counter,
                        val_expected,
                    );
                    (ck, cv)
                })
                .collect();
            // Infer key/value types from first entry; branch only on empty-literal fallback.
            let (key_type, val_type) = compiled_entries
                .first()
                .map(|(k, v)| (k.result_type.clone(), v.result_type.clone()))
                .unwrap_or_else(|| {
                    if let Some((expected_key, expected_val)) = empty_resolved {
                        (expected_key.clone(), expected_val.clone()) // engaged: no warning
                    } else if kind_mismatch {
                        // Error already emitted above; default silently (no double-fire).
                        (Type::String, Type::dimensionless_scalar())
                    } else {
                        diagnostics.push(
                            Diagnostic::warning(
                                "cannot infer key type of empty map literal, defaulting to String",
                            )
                            .with_label(DiagnosticLabel::new(expr.span, "empty map")),
                        );
                        // Warning already emitted above; value defaults silently.
                        (Type::String, Type::dimensionless_scalar())
                    }
                });
            let result_type = Type::Map(Box::new(key_type), Box::new(val_type));
            CompiledExpr::map_literal(compiled_entries, result_type)
        }
        reify_ast::ExprKind::IndexAccess { object, index } => {
            // The source-unit mode resolves a path, and never mints the
            // keyed pre-pass's absolute id; anything else is the generic index.
            let unit = scope.source_unit();
            if let Some(unit) = unit
                && let Ok(compiled) =
                    source_unit_paths::compile_member_path(expr, scope, unit, diagnostics)
            {
                return compiled;
            }
            // Keyed sub bare access: `keyed_sub["key"]` → scoped StructureRef
            // ValueRef at the key-addressed StructureInstance cell (task 3931 γ).
            // Must precede the generic object compilation: the bare `keyed_sub`
            // ident does not resolve as a value on its own. The cell path is
            // `keyed_member_cell(entity, sub, key)` — byte-identical to the SIR-α
            // StructureInstance the eval pass emits.
            if unit.is_none()
                && let reify_ast::ExprKind::Ident(sub_name) = &object.kind
                && let Some(keys) = scope.keyed_sub_keys.get(sub_name.as_str())
            {
                let structure_ref = scope
                    .sub_component_types
                    .get(sub_name.as_str())
                    .map(|s| Type::StructureRef(s.clone()))
                    .unwrap_or(Type::Error);
                if let reify_ast::ExprKind::StringLiteral(key) = &index.kind {
                    if keys.contains(key.as_str()) {
                        let scoped_id = reify_ir::keyed_member_cell(
                            &scope.entity_name,
                            sub_name,
                            &reify_ir::MemberKey::new(key.as_str()),
                        );
                        return CompiledExpr::value_ref(scoped_id, structure_ref);
                    }
                    // Missing literal key (spec §3.4): named diagnostic + Undef.
                    return keyed_missing_key_poison(
                        diagnostics,
                        sub_name,
                        key,
                        expr.span,
                        structure_ref,
                    );
                }
                // Non-literal (computed) keyed index: unsupported in v1 (PRD §6).
                return keyed_computed_index_poison(diagnostics, sub_name, expr.span, structure_ref);
            }
            let compiled_obj = compile_expr_guarded(
                object,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );
            let compiled_idx = compile_expr_guarded(
                index,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );
            // task 4118 γ — IndexAccess-object selector coercion (insertion
            // site #3). After step-4 `faces(b)` / `faces_by_normal(...)` are
            // `Selector(k)`, not `List`. Wrap the object in `ResolveSelector`
            // (→ `List<Geometry>`) so the element type resolves to `Geometry`
            // below, instead of hitting the non-collection hard error. A no-op
            // for any non-`Selector` object — real `List`/`Map` and genuinely
            // non-indexable values pass through unchanged, preserving their
            // existing element-type / hard-error handling. Gated on the same β
            // `type_compatible` rule as sites #1/#2 (centralized in `coerce.rs`).
            let compiled_obj = coerce::coerce_selector_arg(
                compiled_obj,
                &Type::List(Box::new(Type::Geometry)),
            );

            // Infer result type from collection's element type.
            // Anti-cascade guard (task-448): if the object is already
            // poisoned, propagate Type::Error rather than falling back to
            // Type::dimensionless_scalar().
            let result_type = if compiled_obj.result_type.is_error() {
                Type::Error
            } else {
                match &compiled_obj.result_type {
                    Type::List(inner) => (**inner).clone(),
                    Type::Map(_, val) => (**val).clone(),
                    // task-2066: emit a diagnostic instead of silently defaulting to Type::dimensionless_scalar().
                    // Anti-cascade policy: Type::Error propagates downstream via existing
                    // is_error() guards so no cascade of type-mismatch errors follows.
                    _ => {
                        make_poison_type(
                            diagnostics,
                            Diagnostic::error(format!(
                                "cannot index into non-collection type '{}': expected List<_> or Map<_,_>",
                                compiled_obj.result_type
                            ))
                            .with_label(DiagnosticLabel::new(expr.span, "not indexable")),
                        )
                    }
                }
            };
            CompiledExpr::index_access(compiled_obj, compiled_idx, result_type)
        }
        reify_ast::ExprKind::EnumAccess { type_name, variant } => {
            compile_enum_access(type_name, variant, expr.span, enum_defs, diagnostics)
        }
        reify_ast::ExprKind::Match { discriminant, arms } => {
            let compiled_discriminant = compile_expr_guarded(
                discriminant,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );

            // Resolve the discriminant's enum definition and type-arg substitution map once,
            // used below for binder-type lookups in VariantBind patterns (ε/δ).
            // For Type::Applied{name,args} (generic enums, δ #4032), build a subst map by
            // zipping EnumDef.type_params ↔ args so binder types are substituted correctly.
            // For Type::Enum (non-generic, ε), the subst map is empty (identity substitution).
            let (resolved_enum, binder_subst): (
                Option<&reify_ir::EnumDef>,
                std::collections::HashMap<String, Type>,
            ) = match &compiled_discriminant.result_type {
                Type::Enum(enum_name) => (
                    enum_defs.iter().find(|e| e.name == *enum_name),
                    std::collections::HashMap::new(),
                ),
                Type::Applied { name, args } => {
                    let enum_def = enum_defs.iter().find(|e| e.name == *name);
                    let subst = enum_def
                        .map(|e| {
                            e.type_params
                                .iter()
                                .map(|p| p.name.clone())
                                .zip(args.iter().cloned())
                                .collect()
                        })
                        .unwrap_or_default();
                    (enum_def, subst)
                }
                _ => (None, std::collections::HashMap::new()),
            };

            // Lowers a simple (non-binding) pattern to IR.  Shared by the
            // has_bind and non-bind branches below to avoid duplicating the
            // Wildcard / Variant mapping.
            let lower_simple_pattern =
                |p: &reify_ast::MatchPattern| -> reify_ir::CompiledPattern {
                    match p {
                        reify_ast::MatchPattern::Wildcard => reify_ir::CompiledPattern::Wildcard,
                        reify_ast::MatchPattern::Variant(n) => {
                            reify_ir::CompiledPattern::variant(n)
                        }
                        reify_ast::MatchPattern::VariantBind { name, .. } => {
                            // Reached only from the non-bind branch where
                            // has_bind == false, so this arm is structurally
                            // unreachable; degrade to the bare Variant tag as a
                            // safe fallback.
                            reify_ir::CompiledPattern::variant(name)
                        }
                    }
                };

            let compiled_arms: Vec<reify_ir::CompiledMatchArm> = arms
                .iter()
                .map(|arm| {
                    // ε: if the arm contains a VariantBind pattern, allocate binder
                    // cells and compile the body in a cloned scope that carries them.
                    // Mirrors the Lambda arm (expr.rs Lambda branch).
                    let has_bind = arm
                        .patterns
                        .iter()
                        .any(|p| matches!(p, reify_ast::MatchPattern::VariantBind { .. }));

                    if has_bind {
                        // Mint a fresh per-arm entity for binder cell allocation.
                        let arm_entity =
                            format!("$matcharm{}.{}", lambda_counter, scope.binder_stamp());
                        *lambda_counter += 1;

                        let mut arm_scope = scope.clone();

                        let compiled_patterns: Vec<reify_ir::CompiledPattern> = arm
                            .patterns
                            .iter()
                            .map(|p| match p {
                                reify_ast::MatchPattern::VariantBind { name, binders } => {
                                    // Look up declared field types for this variant (anti-cascade:
                                    // Type::Error when unresolved so a bad binder name doesn't
                                    // cascade unresolved-name errors in the body).
                                    let resolved_variant = resolved_enum
                                        .and_then(|e| e.variants.iter().find(|v| v.name == *name));
                                    let declared: &[(String, Type)] = resolved_variant
                                        .map(|v| match &v.payload {
                                            reify_ir::VariantPayload::Named(fields) => {
                                                fields.as_slice()
                                            }
                                            reify_ir::VariantPayload::Unit => &[],
                                        })
                                        .unwrap_or(&[]);

                                    let mut ir_binders: Vec<(String, ValueCellId)> = Vec::new();
                                    for (field_name, binder_name) in binders {
                                        let declared_ty = declared
                                            .iter()
                                            .find(|(n, _)| n == field_name)
                                            .map(|(_, t)| t.clone())
                                            .unwrap_or(Type::Error);
                                        // δ #4032: substitute type params with the discriminant's
                                        // resolved args (empty subst = identity for non-generic enums).
                                        let ty = type_resolution::substitute_type_params(
                                            &declared_ty,
                                            &binder_subst,
                                        );
                                        let cell =
                                            ValueCellId::new(&arm_entity, binder_name);
                                        arm_scope.names.insert(
                                            binder_name.clone(),
                                            (cell.clone(), ty, None),
                                        );
                                        ir_binders.push((field_name.clone(), cell));
                                    }

                                    // Field-set checks (ε §4.3): unknown + missing fields.
                                    // Fire only when discriminant resolves to a known enum
                                    // with this variant declared (anti-cascade otherwise).
                                    if resolved_variant.is_some() {
                                        let declared_names: std::collections::HashSet<&str> =
                                            declared.iter().map(|(n, _)| n.as_str()).collect();
                                        let bound_names: std::collections::HashSet<&str> =
                                            binders.iter().map(|(f, _)| f.as_str()).collect();

                                        // Unknown-field check: bound field not declared.
                                        for (field_name, _) in binders {
                                            if !declared_names.contains(field_name.as_str()) {
                                                diagnostics.push(
                                                    Diagnostic::error(format!(
                                                        "pattern for variant '{}' binds unknown field '{}'",
                                                        name, field_name
                                                    ))
                                                    .with_code(DiagnosticCode::PatternUnknownField)
                                                    .with_label(DiagnosticLabel::new(
                                                        arm.span,
                                                        format!("unknown field '{}'", field_name),
                                                    )),
                                                );
                                            }
                                        }

                                        // Missing-field check: declared field not bound.
                                        for (decl_name, _) in declared {
                                            if !bound_names.contains(decl_name.as_str()) {
                                                diagnostics.push(
                                                    Diagnostic::error(format!(
                                                        "pattern for variant '{}' is missing field '{}'",
                                                        name, decl_name
                                                    ))
                                                    .with_code(DiagnosticCode::PatternMissingField)
                                                    .with_label(DiagnosticLabel::new(
                                                        arm.span,
                                                        format!("missing field '{}'", decl_name),
                                                    )),
                                                );
                                            }
                                        }
                                    }

                                    reify_ir::CompiledPattern::VariantBind {
                                        name: name.clone(),
                                        binders: ir_binders,
                                    }
                                }
                                _ => lower_simple_pattern(p),
                            })
                            .collect();

                        let body = compile_expr_guarded(
                            &arm.body,
                            &arm_scope,
                            enum_defs,
                            functions,
                            diagnostics,
                            current_guard,
                            lambda_counter,
                        );
                        reify_ir::CompiledMatchArm { patterns: compiled_patterns, body }
                    } else {
                        // Wildcard / bare-Variant arms: body compiles in outer scope.
                        let body = compile_expr_guarded(
                            &arm.body,
                            scope,
                            enum_defs,
                            functions,
                            diagnostics,
                            current_guard,
                            lambda_counter,
                        );
                        let compiled_patterns: Vec<reify_ir::CompiledPattern> = arm
                            .patterns
                            .iter()
                            .map(lower_simple_pattern)
                            .collect();
                        reify_ir::CompiledMatchArm { patterns: compiled_patterns, body }
                    }
                })
                .collect();

            // Result type from the first arm's body.
            // NOTE: the grammar requires at least one arm so an empty arms
            // list is an ICE path unreachable from user code.
            let result_type = compiled_arms
                .first()
                .map(|a| a.body.result_type.clone())
                .unwrap_or_else(|| {
                    // Anti-cascade (task-1921): Type::Error fallback keeps the ICE diagnostic
                    // from cascading into downstream type-mismatch errors.
                    make_poison_type(
                        diagnostics,
                        Diagnostic::error(
                            "internal compiler error: match expression has no arms; cannot infer result type",
                        )
                        .with_label(DiagnosticLabel::new(expr.span, "ICE: match with no arms")),
                    )
                });

            // Exhaustiveness check: if discriminant is a known enum type,
            // verify all variants are covered by arm patterns or a wildcard.
            // δ #4032: also handle Type::Applied{name,..} (generic enums) by
            // resolving the enum_def from the Applied name — tag-only exhaustiveness
            // is independent of type args, so the existing logic applies unchanged.
            let exhaustiveness_enum_name: Option<&str> = match &compiled_discriminant.result_type {
                Type::Enum(n) => Some(n.as_str()),
                Type::Applied { name, .. } => Some(name.as_str()),
                _ => None,
            };
            if let Some(enum_name) = exhaustiveness_enum_name
                && let Some(enum_def) = enum_defs.iter().find(|e| e.name == enum_name)
            {
                let has_wildcard = compiled_arms
                    .iter()
                    .any(|arm| arm.patterns.iter().any(|p| matches!(p, reify_ir::CompiledPattern::Wildcard)));

                if !has_wildcard {
                    let covered: std::collections::HashSet<&str> = compiled_arms
                        .iter()
                        .flat_map(|arm| arm.patterns.iter().filter_map(|p| p.tag_name()))
                        .collect();

                    let missing: Vec<&str> = enum_def
                        .variants
                        .iter()
                        .filter(|v| !covered.contains(v.name.as_str()))
                        .map(|v| v.name.as_str())
                        .collect();

                    if !missing.is_empty() {
                        diagnostics.push(
                            Diagnostic::error(format!(
                                "non-exhaustive match on '{}': missing variant(s) {}",
                                enum_name,
                                missing.join(", ")
                            ))
                            .with_label(DiagnosticLabel::new(expr.span, "missing variants")),
                        );
                    }
                }
            }

            // Content hash: tag TAG_MATCH + discriminant + all arms
            let mut content_hash =
                ContentHash::of(&[TAG_MATCH]).combine(compiled_discriminant.content_hash);
            for arm in &compiled_arms {
                for pattern in &arm.patterns {
                    content_hash = content_hash.combine(pattern.hash_token());
                }
                content_hash = content_hash.combine(arm.body.content_hash);
            }

            CompiledExpr {
                kind: CompiledExprKind::Match {
                    discriminant: Box::new(compiled_discriminant),
                    arms: compiled_arms,
                },
                result_type,
                content_hash,
            }
        }
        reify_ast::ExprKind::Auto { .. } => {
            // Every binding site reads `auto` via `extract_auto_free` before it
            // compiles any expression, so reaching this arm means `auto` appeared
            // outside a binding site. The Undef literal is the anti-cascade
            // fallback for that case; E_AUTO_NOT_AT_BINDING_SITE covers the
            // reachable operand positions before they get here.
            CompiledExpr::literal(Value::Undef, Type::dimensionless_scalar())
        }
        reify_ast::ExprKind::Conditional {
            condition,
            then_branch,
            else_branch,
        } => {
            let compiled_cond = compile_expr_guarded(
                condition,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );
            let compiled_then = compile_expr_guarded(
                then_branch,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );
            let compiled_else = compile_expr_guarded(
                else_branch,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );
            let result_type = compiled_then.result_type.clone();

            let content_hash = ContentHash::of(&[TAG_CONDITIONAL])
                .combine(compiled_cond.content_hash)
                .combine(compiled_then.content_hash)
                .combine(compiled_else.content_hash);

            CompiledExpr {
                kind: CompiledExprKind::Conditional {
                    condition: Box::new(compiled_cond),
                    then_branch: Box::new(compiled_then),
                    else_branch: Box::new(compiled_else),
                },
                result_type,
                content_hash,
            }
        }
        reify_ast::ExprKind::Lambda { params, body } => {
            let lambda_entity = format!("$lambda{}.{}", lambda_counter, scope.binder_stamp());
            *lambda_counter += 1;

            let mut lambda_scope = scope.clone();
            let mut compiled_params: Vec<(String, Option<Type>)> = Vec::new();
            let mut param_types: Vec<Type> = Vec::new();
            let mut param_ids: Vec<ValueCellId> = Vec::new();

            for param in params {
                let ty = if let Some(type_expr) = &param.type_expr {
                    // Extract name from Named; DimensionalOp can't appear as a lambda param type.
                    let name_opt = match &type_expr.kind {
                        reify_ast::TypeExprKind::Named { name, .. } => Some(name.as_str()),
                        reify_ast::TypeExprKind::DimensionalOp { .. } => None,
                        reify_ast::TypeExprKind::IntegerLiteral(_) => None,
                        // Auto type-args cannot be used as lambda param types;
                        // they are resolved only at sub-component call-sites (auto_type_param_phase.rs).
                        reify_ast::TypeExprKind::Auto { .. } => None,
                        // Qualified assoc-type refs cannot be used as lambda param types here;
                        // resolution deferred to task ιₑ.
                        reify_ast::TypeExprKind::QualifiedAssoc { .. } => None,
                        // A function / arrow type `(T) -> U` (task 4595) has no single
                        // type *name* to feed resolve_type_name; an explicitly
                        // arrow-typed lambda param is not resolved on this path
                        // (untyped lambda params — the map_or case — infer separately).
                        reify_ast::TypeExprKind::Function { .. } => None,
                    };
                    if let Some(name) = name_opt {
                        match resolve_type_name(name) {
                            Some(t) => t,
                            None => {
                                // Anti-cascade (task-1921): Type::Error propagates through body
                                // via consumer guards in infer_binop_type / implicitly_converts_to.
                                make_poison_type(
                                    diagnostics,
                                    Diagnostic::error(format!(
                                        "unresolved type in lambda param '{}': {}",
                                        param.name, name
                                    ))
                                    .with_code(DiagnosticCode::UnresolvedType),
                                )
                            }
                        }
                    } else {
                        // Anti-cascade (task-1921): same rationale as Named arm above.
                        make_poison_type(
                            diagnostics,
                            Diagnostic::error(format!(
                                "unresolved type in lambda param '{}': {}",
                                param.name, type_expr
                            ))
                            .with_code(DiagnosticCode::UnresolvedType),
                        )
                    }
                } else {
                    Type::dimensionless_scalar() // ds-sentinel:allow unannotated lambda param defaults to Real (language default, not an error fallback)
                };

                let param_id = ValueCellId::new(&lambda_entity, &param.name);
                lambda_scope
                    .names
                    .insert(param.name.clone(), (param_id.clone(), ty.clone(), None));

                param_ids.push(param_id);
                param_types.push(ty.clone());
                compiled_params.push((param.name.clone(), param.type_expr.as_ref().map(|_| ty)));
            }

            // Compile body in the nested scope
            let compiled_body = compile_expr_guarded(
                body,
                &lambda_scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );

            // Capture analysis: collect ValueRefs in body, filter out lambda params
            let lambda_param_set: HashSet<ValueCellId> = param_ids.iter().cloned().collect();
            let all_refs = collect_body_refs(&compiled_body);
            let mut seen = HashSet::new();
            let mut captures: Vec<ValueCellId> = Vec::new();
            for id in all_refs {
                if !lambda_param_set.contains(&id) && seen.insert(id.clone()) {
                    captures.push(id);
                }
            }

            let return_type = compiled_body.result_type.clone();
            let result_type = Type::Function {
                params: param_types,
                return_type: Box::new(return_type),
            };

            CompiledExpr::lambda(
                compiled_params,
                param_ids,
                compiled_body,
                captures,
                result_type,
            )
        }
        reify_ast::ExprKind::Quantifier {
            kind,
            variable,
            collection,
            predicate,
            ..
        } => {
            let quant_entity = format!("$quant{}.{}", lambda_counter, scope.binder_stamp());
            *lambda_counter += 1;

            // Compile collection in the outer scope
            let compiled_collection = compile_expr_guarded(
                collection,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );

            // Create a nested scope with the bound variable
            let mut quant_scope = scope.clone();
            let variable_id = ValueCellId::new(&quant_entity, variable);
            // Infer element type from the collection's result type.
            // Anti-cascade guard (task-448): if the collection is already
            // poisoned, propagate Type::Error into elem_type rather than
            // falling back to Type::dimensionless_scalar().
            let elem_type = if compiled_collection.result_type.is_error() {
                Type::Error
            } else {
                match &compiled_collection.result_type {
                    Type::List(elem) | Type::Set(elem) => *elem.clone(),
                    // task-2066: emit a diagnostic instead of silently defaulting to Type::dimensionless_scalar().
                    // Type::Error propagates into quant_scope so the bound variable also
                    // carries Type::Error; existing is_error() guards in the predicate suppress
                    // cascade (anti-cascade policy).
                    _ => {
                        make_poison_type(
                            diagnostics,
                            Diagnostic::error(format!(
                                "cannot iterate over non-collection type '{}' in forall/exists: expected List<_> or Set<_>",
                                compiled_collection.result_type
                            ))
                            .with_label(DiagnosticLabel::new(expr.span, "not iterable")),
                        )
                    }
                }
            };
            quant_scope
                .names
                .insert(variable.clone(), (variable_id.clone(), elem_type, None));

            // Compile predicate in the nested scope
            let compiled_predicate = compile_expr_guarded(
                predicate,
                &quant_scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );

            let compiled_kind = match kind {
                reify_ast::QuantifierKind::ForAll => reify_ast::QuantifierKind::ForAll,
                reify_ast::QuantifierKind::Exists => reify_ast::QuantifierKind::Exists,
            };

            CompiledExpr::quantifier(
                compiled_kind,
                variable.clone(),
                variable_id,
                compiled_collection,
                compiled_predicate,
            )
        }
        reify_ast::ExprKind::AdHocSelector {
            base,
            selector,
            args,
        } => {
            // ── task 4143: semantic gate — reject `auto` in ad-hoc selector args ──
            // Mirrors the FunctionCall and TraitStaticCall gates. Neither is a binding site;
            // no structure-construction exemption. Gate fires before selector resolution,
            // arg-count checks, geometry-availability checks, and base resolution —
            // yielding exactly one diagnostic on the poison path (anti-cascade).
            if let Some(poison) = reject_auto_in_arg_list(
                args,
                || format!("an ad-hoc selector argument (@{})", selector),
                diagnostics,
            ) {
                return poison;
            }

            // Resolve selector kind.
            // `n` is captured immediately before the push inside the `unknown` arm so it
            // cannot be falsely whitelisted by any future diagnostic added to the other arms.
            let selector_kind = match selector.as_str() {
                "face" => SelectorKind::Face,
                "point" => SelectorKind::Point,
                "edge" => SelectorKind::Edge,
                unknown => {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!(
                            "unknown selector kind '@{}'; expected face, point, or edge",
                            unknown
                        ))
                        .with_label(DiagnosticLabel::new(expr.span, "unknown selector")),
                    );
                }
            };

            // Validate argument count and types per selector kind
            match selector_kind {
                SelectorKind::Face | SelectorKind::Edge => {
                    if args.len() != 1 {
                        // Anti-cascade (task-448/task-1912/task-1921): helper pushes; propagate poison.
                        push_labeled_arg_count_error(
                            format!(
                                "@{} expects exactly 1 argument (a string name), got {}",
                                selector,
                                args.len()
                            ),
                            expr.span,
                            diagnostics,
                        );
                        return propagate_poison();
                    }
                    // Check that the argument is a string literal (type check)
                    if let reify_ast::ExprKind::NumberLiteral { .. } = &args[0].kind {
                        // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                        return make_poison_literal(
                            diagnostics,
                            Diagnostic::error(format!(
                                "@{} expects a string argument for the face/edge name, got a numeric type",
                                selector
                            ))
                            .with_label(DiagnosticLabel::new(
                                args[0].span,
                                "expected string",
                            )),
                        );
                    }
                }
                SelectorKind::Point => {
                    if args.len() != 3 {
                        // Anti-cascade (task-448/task-1912/task-1921): helper pushes; propagate poison.
                        push_labeled_arg_count_error(
                            format!(
                                "@point expects exactly 3 coordinate arguments, got {}",
                                args.len()
                            ),
                            expr.span,
                            diagnostics,
                        );
                        return propagate_poison();
                    }
                }
            }

            // Geometry availability check: @face/@edge on a direct port in the current
            // scope requires the structure to have geometry declarations.
            if matches!(selector_kind, SelectorKind::Face | SelectorKind::Edge) {
                let is_direct_port = matches!(&base.kind, reify_ast::ExprKind::Ident(name) if scope.port_names.contains(name.as_str()));
                if is_direct_port && !scope.has_geometry {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!(
                            "@{} requires the structure to have geometry, but no geometry declarations found",
                            selector
                        ))
                        .with_label(DiagnosticLabel::new(
                            expr.span,
                            "no geometry in this structure",
                        )),
                    );
                }
            }

            // Resolve the base expression as a port reference. Ports are not
            // regular value cells so we compile the base to a string literal
            // containing the port path. The evaluator (task 250) interprets
            // this to find the geometry context.
            let compiled_base = match &base.kind {
                reify_ast::ExprKind::Ident(name) => {
                    // Validate: must be a known port or a scope variable (e.g. forall var)
                    if !scope.port_names.contains(name.as_str()) && scope.resolve(name).is_none() {
                        // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                        return make_poison_literal(
                            diagnostics,
                            Diagnostic::error(format!(
                                "unresolved port or variable '{}' in ad-hoc selector",
                                name
                            ))
                            .with_label(DiagnosticLabel::new(base.span, "unknown name")),
                        );
                    }
                    CompiledExpr::literal(Value::String(name.clone()), Type::String)
                }
                reify_ast::ExprKind::MemberAccess { object, member } => {
                    // Sub-component or variable member: "sub.port" or "var.port"
                    if let reify_ast::ExprKind::Ident(obj_name) = &object.kind {
                        CompiledExpr::literal(
                            Value::String(format!("{}.{}", obj_name, member)),
                            Type::String,
                        )
                    } else {
                        // Complex base expression — compile normally
                        compile_expr_guarded(
                            base,
                            scope,
                            enum_defs,
                            functions,
                            diagnostics,
                            current_guard,
                            lambda_counter,
                        )
                    }
                }
                _ => {
                    // Anything else — compile normally
                    compile_expr_guarded(
                        base,
                        scope,
                        enum_defs,
                        functions,
                        diagnostics,
                        current_guard,
                        lambda_counter,
                    )
                }
            };

            let compiled_args: Vec<CompiledExpr> = args
                .iter()
                .map(|arg| {
                    compile_expr_guarded(
                        arg,
                        scope,
                        enum_defs,
                        functions,
                        diagnostics,
                        current_guard,
                        lambda_counter,
                    )
                })
                .collect();

            CompiledExpr::ad_hoc_selector(compiled_base, selector_kind, compiled_args)
        }
        reify_ast::ExprKind::QualifiedAccess { qualifier, member } => {
            // Resolve `TraitName::member` to the member's ValueCellId in the current scope.
            // Only simple `Ident::member` form is supported.
            let trait_name = match &qualifier.kind {
                reify_ast::ExprKind::Ident(name) => name.clone(),
                _ => {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(
                            "unsupported qualified access: only 'TraitName::member' form is supported",
                        )
                        .with_label(DiagnosticLabel::new(expr.span, "unsupported form")),
                    );
                }
            };

            // Validate trait existence.
            let members = match scope.trait_members.get(&trait_name) {
                None => {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!("trait '{}' not found", trait_name))
                            .with_label(DiagnosticLabel::new(expr.span, "unknown trait")),
                    );
                }
                Some(m) => m,
            };

            // Validate member existence in trait.
            if !members.contains(member.as_str()) {
                // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                return make_poison_literal(
                    diagnostics,
                    Diagnostic::error(format!(
                        "member '{}' not defined in trait '{}'",
                        member, trait_name
                    ))
                    .with_label(DiagnosticLabel::new(expr.span, "not in trait")),
                );
            }

            if let Some(unit) = scope.source_unit()
                && let Some(read) = source_unit_paths::compile_trait_qualified(member, scope, unit)
            {
                return read;
            }

            // Resolve the member in the current scope (the structure should have it
            // because it conforms to the trait).
            match scope.resolve(member) {
                Some((id, ty)) => CompiledExpr::value_ref(id.clone(), ty.clone()),
                None => {
                    // Member not found in scope.  Conformance checking will report the
                    // missing member as a separate error.  Emit an info diagnostic here
                    // so this path is visible if conformance checking is ever bypassed
                    // or reordered in the future.
                    diagnostics.push(
                        Diagnostic::info(format!(
                            "qualified access '{}::{}': member not found in scope; \
                             conformance checking should report the missing member separately",
                            trait_name, member,
                        ))
                        .with_label(DiagnosticLabel::new(expr.span, "member not found in scope")),
                    );
                    CompiledExpr::literal(Value::Undef, Type::dimensionless_scalar())
                }
            }
        }
        reify_ast::ExprKind::InstanceQualifiedAccess { object, qualified } => {
            // Resolve `sub.(TraitName::member)` to a ValueCellId for the sub's member.

            // Extract the sub-component name.
            let sub_name = match &object.kind {
                reify_ast::ExprKind::Ident(name) => name.clone(),
                _ => {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(
                            "unsupported instance qualified access: object must be an identifier",
                        )
                        .with_label(DiagnosticLabel::new(object.span, "unsupported")),
                    );
                }
            };

            // Extract trait_name and member from the qualified access part.
            let (trait_name, member) = match &qualified.kind {
                reify_ast::ExprKind::QualifiedAccess { qualifier, member } => {
                    match &qualifier.kind {
                        reify_ast::ExprKind::Ident(name) => (name.clone(), member.clone()),
                        _ => {
                            // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                            return make_poison_literal(
                                diagnostics,
                                Diagnostic::error(
                                    "unsupported qualified access in instance access",
                                )
                                .with_label(DiagnosticLabel::new(
                                    qualified.span,
                                    "unsupported form",
                                )),
                            );
                        }
                    }
                }
                _ => {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(
                            "expected 'Trait::member' form in instance qualified access",
                        )
                        .with_label(DiagnosticLabel::new(
                            qualified.span,
                            "expected qualified access",
                        )),
                    );
                }
            };

            if let Some(unit) = scope.source_unit() {
                return source_unit_paths::compile_qualified_member(
                    &sub_name,
                    &trait_name,
                    &member,
                    scope,
                    unit,
                    expr.span,
                    diagnostics,
                );
            }

            // Look up the sub-component's structure type.
            let structure_name = match scope.sub_component_types.get(&sub_name) {
                Some(s) => s.clone(),
                None => {
                    // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!("unknown sub-component '{}'", sub_name))
                            .with_label(DiagnosticLabel::new(expr.span, "unknown sub-component")),
                    );
                }
            };

            // Check if the sub-component's structure implements the referenced trait.
            let trait_bounds = scope
                .sub_structure_traits
                .get(&structure_name)
                .cloned()
                .unwrap_or_default();
            if !trait_bounds.contains(&trait_name) {
                // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                return make_poison_literal(
                    diagnostics,
                    Diagnostic::error(format!(
                        "sub-component '{}' (type '{}') does not implement trait '{}'",
                        sub_name, structure_name, trait_name
                    ))
                    .with_code(DiagnosticCode::TraitNotImplemented)
                    .with_label(DiagnosticLabel::new(expr.span, "trait not implemented")),
                );
            }

            // Optionally validate the member exists in the trait.
            if let Some(members) = scope.trait_members.get(&trait_name)
                && !members.contains(member.as_str())
            {
                // Anti-cascade (task-448/task-1912/task-1921): poison to prevent follow-on cascade.
                return make_poison_literal(
                    diagnostics,
                    Diagnostic::error(format!(
                        "member '{}' not defined in trait '{}'",
                        member, trait_name
                    ))
                    .with_label(DiagnosticLabel::new(expr.span, "not in trait")),
                );
            }

            // Generate ValueCellId for the sub-component's member.
            // The eval engine scopes sub-components as "{parent}.{sub_name}".
            let scoped_entity = format!("{}.{}", scope.entity_name, sub_name);
            let id = ValueCellId::new(&scoped_entity, &member);
            // Infer member type from the sub's structure member types if available.
            // sub_member_types covers ALL subs (collection and non-collection), so it is
            // the authoritative source here.  If a sub exists but the member is missing,
            // the invariant is violated and the ICE branch below is the correct outcome.
            let ty = scope
                .sub_member_types
                .get(&sub_name)
                .and_then(|m| m.get(&member))
                .cloned()
                .unwrap_or_else(|| {
                    // Anti-cascade (task-1921): Type::Error fallback keeps the ICE diagnostic
                    // from cascading into downstream type-mismatch errors.
                    make_poison_type(
                        diagnostics,
                        Diagnostic::error(format!(
                            "internal compiler error: unresolved sub-member type for '{}.{}'",
                            sub_name, member
                        ))
                        .with_label(DiagnosticLabel::new(
                            expr.span,
                            "ICE: sub-member type not registered",
                        )),
                    )
                });
            CompiledExpr::value_ref(id, ty)
        }
        // ── task ζ 3941: trait-instance fn dispatch ─────────────────────────────
        // `obj.(Trait::method)(args)` — an instance call dispatched to the
        // receiver's per-conformer associated function (override-or-default).
        //
        // Mirrors the TraitStaticCall arm (reject `auto` → compile args → build
        // symbol → lower to UserFunctionCall) but: (i) compiles the `object`
        // receiver and requires a structure type `S`; (ii) prepends the compiled
        // object as the bound `self` argument; (iii) validates (trait, method)
        // and types the call from the trait contract threaded into
        // `scope.trait_assoc_fn_overloads` — the per-conformer CompiledFunction
        // is registered into the module function table only by the post-entity
        // pass, so it is not yet resolvable via overload here. Override-beats-
        // default falls out of the per-conformer symbol routing over δ's table.
        reify_ast::ExprKind::TraitMethodCall { object, trait_name, method, args } => {
            // (1) Reject `auto` in the argument list (not a binding site; mirrors
            //     the static-call / function-call gate). The `self` receiver is
            //     the compiled object, not a syntactic arg, so it is never scanned.
            if let Some(poison) = reject_auto_in_arg_list(
                args,
                || format!("a trait-method-call argument ({}::{})", trait_name, method),
                diagnostics,
            ) {
                return poison;
            }

            // (2) Compile the receiver object and require a structure/trait-object
            //     type. A bare `sub pin` compiles to a StructureRef-typed ValueRef
            //     whose `__self` cell holds a Value::StructureInstance.
            let compiled_object = compile_expr_guarded(
                object,
                scope,
                enum_defs,
                functions,
                diagnostics,
                current_guard,
                lambda_counter,
            );
            let conformer = match &compiled_object.result_type {
                Type::StructureRef(s) => s.clone(),
                // A trait-object receiver carries the ERASED trait name, not a
                // concrete conformer. The per-conformer dispatch symbol
                // `instance_assoc_fn_symbol(s, trait, method)` needs a concrete
                // registered structure; for a `TraitObject`, `s` is the trait
                // itself (traits are not in the template registry and the
                // registration pass emits no symbol for them), so lowering it
                // would silently resolve to `Value::Undef` at eval. ζ is static
                // (compile-time, per-conformer) dispatch only — dynamic dispatch
                // over a trait object is out of scope — so reject it with a clear
                // diagnostic rather than emit an unresolvable symbol (reviewer
                // amendment, robustness).
                Type::TraitObject(s) => {
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!(
                            "instance trait-method call '{}::{}' is not supported on a \
                             trait-object receiver (type 'dyn {}'); call it on a concrete \
                             conforming structure instance instead",
                            trait_name, method, s
                        ))
                        .with_label(DiagnosticLabel::new(
                            object.span,
                            "dynamic dispatch over a trait object is not supported",
                        )),
                    );
                }
                // Object already poisoned upstream — propagate without a new
                // error (anti-cascade).
                Type::Error => return CompiledExpr::literal(Value::Undef, Type::Error),
                other => {
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!(
                            "instance trait-method call '{}::{}' requires a structure \
                             receiver, but the object has type '{}'",
                            trait_name, method, other
                        ))
                        .with_label(DiagnosticLabel::new(
                            object.span,
                            "not a structure instance",
                        )),
                    );
                }
            };

            // (3) Compile each argument.
            let compiled_args: Vec<CompiledExpr> = args
                .iter()
                .map(|arg| {
                    compile_expr_guarded(
                        arg,
                        scope,
                        enum_defs,
                        functions,
                        diagnostics,
                        current_guard,
                        lambda_counter,
                    )
                })
                .collect();

            // (4)+(5) Validate (trait, method) and resolve the return type via
            //         overload resolution against the arg types threaded in scope.
            //         A absent trait/method ⇒ E_TRAIT_METHOD_UNKNOWN (anti-cascade
            //         poison). Resolution is tier 3
            //         (`reify_core::overload::slot_matches_wildcard_tier`) plus the
            //         exact-match tie-break; no head tier, NO Int→Real. (ε #3943)
            //
            //         `is_generic` is the candidate's own (a non-empty fn ∪ trait
            //         type-param scope, `AssocFnDispatchCandidate`). Pinned by
            //         `dispatch_trait_generic_{type,dim}_param_slot_is_a_wildcard` and
            //         `dispatch_concrete_param_slot_rejects_mismatched_arg` in
            //         tests/harness_traits/trait_assoc_fn_overload_tests.rs.
            let symbol = instance_assoc_fn_symbol(&conformer, trait_name, method);
            let overloads = scope
                .trait_assoc_fn_overloads
                .get(trait_name.as_str())
                .and_then(|m| m.get(method.as_str()));
            let return_type = match overloads {
                None => {
                    // Trait or method absent from scope — E_TRAIT_METHOD_UNKNOWN.
                    // Refine the message using scope.trait_members (mirrors the
                    // static arm's known-trait / known-member discrimination).
                    let detail = if let Some(members) =
                        scope.trait_members.get(trait_name.as_str())
                    {
                        if members.contains(method.as_str()) {
                            // Known member, but not an instance assoc fn — a
                            // param/let/sub, or a no-`self` static fn (which is
                            // dispatched via `Trait::method(…)` instead).
                            format!(
                                "trait '{}' member '{}' is not an instance associated \
                                 function; it cannot be called as obj.({}::{})(…)",
                                trait_name, method, trait_name, method
                            )
                        } else {
                            format!(
                                "trait '{}' has no associated function '{}'",
                                trait_name, method
                            )
                        }
                    } else {
                        format!(
                            "unknown trait '{}' in instance call '{}::{}'",
                            trait_name, trait_name, method
                        )
                    };
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(detail)
                            .with_code(DiagnosticCode::TraitMethodUnknown)
                            .with_label(DiagnosticLabel::new(
                                expr.span,
                                "unknown trait method",
                            )),
                    );
                }
                Some(candidates) => {
                    // Overload resolution: match compiled arg types against non-self
                    // params. `compiled_args` holds only the non-self args (the self
                    // receiver is compiled separately and prepended in step (6)).
                    let arg_types: Vec<Type> =
                        compiled_args.iter().map(|a| a.result_type.clone()).collect();
                    // Anti-cascade: if any argument failed to compile (Type::Error),
                    // skip overload resolution — the upstream arg error was already
                    // reported. Emitting an additional "no overload matches" diagnostic
                    // on top of an already-reported error would be redundant and
                    // confusing. (ε #3943 amendment §2)
                    if arg_types.contains(&Type::Error) {
                        return propagate_poison();
                    }
                    let matches: Vec<&AssocFnDispatchCandidate> = candidates
                        .iter()
                        .filter(|c| {
                            let params = &c.sig().params;
                            params.len() == arg_types.len()
                                && params
                                    .iter()
                                    .zip(arg_types.iter())
                                    .all(|(param_ty, arg_ty)| {
                                        slot_matches_wildcard_tier(param_ty, arg_ty, c.is_generic())
                                    })
                        })
                        .collect();
                    // Tiebreak: prefer candidates with ALL exact matches (no
                    // wildcard relaxation), mirroring `resolve_function_overload`'s
                    // exact-match tiebreak.
                    let exact: Vec<&AssocFnDispatchCandidate> = matches
                        .iter()
                        .copied()
                        .filter(|c| {
                            c.sig()
                                .params
                                .iter()
                                .zip(arg_types.iter())
                                .all(|(param_ty, arg_ty)| param_ty == arg_ty)
                        })
                        .collect();
                    let resolved = if exact.is_empty() { matches } else { exact };
                    match resolved.len() {
                        // Exactly one match — type from the resolved overload's
                        // return type, instantiated against the arg types.
                        1 => {
                            let candidate = resolved[0];
                            match instantiate_return_type(
                                candidate.is_generic(),
                                &candidate.sig().params,
                                &candidate.sig().return_type,
                                &symbol,
                                &arg_types,
                                expr.span,
                            ) {
                                Ok(ty) => ty,
                                Err(diagnostic) => {
                                    return make_poison_literal(diagnostics, diagnostic);
                                }
                            }
                        }
                        // Ambiguous: ≥2 overloads match — emit AmbiguousCall + poison
                        // (anti-cascade). Mirrors the free-fn OverloadResolution::Ambiguous
                        // arm at ~expr.rs:2516 in message shape and DiagnosticLabel.
                        _ if resolved.len() > 1 => {
                            let candidate_sigs: Vec<String> = resolved
                                .iter()
                                .map(|c| {
                                    let sig = c.sig();
                                    format!(
                                        "fn {}(self{}) -> {}",
                                        method,
                                        if sig.params.is_empty() {
                                            String::new()
                                        } else {
                                            format!(
                                                ", {}",
                                                sig.params
                                                    .iter()
                                                    .map(|p| format!("{}", p))
                                                    .collect::<Vec<_>>()
                                                    .join(", ")
                                            )
                                        },
                                        sig.return_type
                                    )
                                })
                                .collect();
                            return make_poison_literal(
                                diagnostics,
                                Diagnostic::error(format!(
                                    "ambiguous instance call: {} overloads of '{}::{}' \
                                     match argument types ({}): {}",
                                    resolved.len(),
                                    trait_name,
                                    method,
                                    arg_types
                                        .iter()
                                        .map(|t| format!("{}", t))
                                        .collect::<Vec<_>>()
                                        .join(", "),
                                    candidate_sigs.join("; ")
                                ))
                                .with_code(DiagnosticCode::AmbiguousCall)
                                .with_label(DiagnosticLabel::new(
                                    expr.span,
                                    "ambiguous call",
                                )),
                            );
                        }
                        // Zero matches: the method name exists in the trait but no
                        // overload's arity or param types match the supplied args.
                        // Emit a clear diagnostic (anti-cascade poison).
                        _ => {
                            return make_poison_literal(
                                diagnostics,
                                Diagnostic::error(format!(
                                    "no associated function overload of '{}::{}' matches \
                                     argument types ({})",
                                    trait_name,
                                    method,
                                    arg_types
                                        .iter()
                                        .map(|t| format!("{}", t))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ))
                                .with_code(DiagnosticCode::TraitMethodUnknown)
                                .with_label(DiagnosticLabel::new(
                                    expr.span,
                                    "no matching overload",
                                )),
                            );
                        }
                    }
                }
            };

            // (5b) Conformance gate. The lowered symbol is only registered into
            //      the module function table when the receiver's conformer actually
            //      provides this `(trait, method)` assoc fn (δ's per-conformer
            //      `assoc_fns` table). The `(4)+(5)` check above only confirms the
            //      trait *globally* declares the method — it is keyed by trait name
            //      across the whole registry, NOT by the receiver's conformance. So
            //      `pin.(SomeTrait::method)()` where `Pin` never declared
            //      `: SomeTrait` (yet `SomeTrait::method` exists elsewhere) passes
            //      (4)+(5), lowers to the symbol `Pin::SomeTrait::method` that the
            //      registration pass never emits, and would silently evaluate to
            //      `Value::Undef`. Reject the non-conformance as a compile error
            //      instead (reviewer amendment, robustness).
            //
            //      Gated on a present `sub_assoc_fn_keys` entry so only known
            //      sub-component receivers — the supported receiver shape, which
            //      carry a conformer→assoc-fn-keys record — are checked; a
            //      StructureRef arriving from any other source keeps its prior
            //      behavior rather than being false-positived. Keys are keyed by the
            //      DECLARING trait (the conformance checker resolves it across the
            //      refinement chain), so a refinement-inherited `obj.(Parent::m)()`
            //      validates correctly — unlike the direct-only trait-bound list.
            if let Some(keys) = scope.sub_assoc_fn_keys.get(&conformer)
                && !keys.contains(&(trait_name.clone(), method.clone()))
            {
                return make_poison_literal(
                    diagnostics,
                    Diagnostic::error(format!(
                        "structure '{}' does not implement trait '{}', so '{}::{}' \
                         cannot be called on an instance of it",
                        conformer, trait_name, trait_name, method
                    ))
                    .with_code(DiagnosticCode::TraitNotImplemented)
                    .with_label(DiagnosticLabel::new(expr.span, "trait not implemented")),
                );
            }

            // (6) Lower to a UserFunctionCall of the per-conformer symbol, with
            //     the compiled object prepended as the bound `self` argument. The
            //     symbol is the sole source of truth shared with the registration
            //     pass; eval resolves it via find_matching_compiled_function
            //     (exact self-type match).
            let mut call_args = Vec::with_capacity(compiled_args.len() + 1);
            call_args.push(compiled_object);
            call_args.extend(compiled_args);
            build_user_function_call_expr(&symbol, call_args, return_type)
        }
        // ── task η 3945: trait-static fn dispatch ────────────────────────────────
        // `Trait::fn(args)` — a no-self, no-receiver call that resolves directly
        // to the trait's body-carrying static assoc fn (PRD §5.2, §6).
        //
        // The producer side (traits_phase.rs tail of phase_traits) registered each
        // such fn as a `CompiledFunction` named `"Trait::method"` in ctx.functions.
        // Here we simply look up that namespaced symbol via the normal overload
        // resolver and lower to a `UserFunctionCall` — no new eval entry point needed.
        //
        // Name-drift guard: both sites call `trait_static_fn_symbol(trait, method)`
        // so the symbol is byte-for-byte identical.
        reify_ast::ExprKind::TraitStaticCall { trait_name, method, args } => {
            // ── task 4143: semantic gate — reject `auto` in trait-static-call args ──
            // Mirrors the FunctionCall gate (task 3808). Neither TraitStaticCall nor
            // AdHocSelector is a binding site (no structure-construction exemption applies).
            // Scanning raw AST args before any compilation avoids wasted work on poisoned subtrees.
            if let Some(poison) = reject_auto_in_arg_list(
                args,
                || format!("a trait-static-call argument ({}::{})", trait_name, method),
                diagnostics,
            ) {
                return poison;
            }

            // Compile each argument.
            let compiled_args: Vec<CompiledExpr> = args
                .iter()
                .map(|arg| {
                    compile_expr_guarded(
                        arg,
                        scope,
                        enum_defs,
                        functions,
                        diagnostics,
                        current_guard,
                        lambda_counter,
                    )
                })
                .collect();

            let arg_types: Vec<Type> = compiled_args
                .iter()
                .map(|a| a.result_type.clone())
                .collect();

            // Build the namespaced symbol (sole source of truth).
            let symbol = trait_static_fn_symbol(trait_name, method);

            match resolve_function_overload(&symbol, &arg_types, functions) {
                OverloadResolution::Resolved(matched_fn) => {
                    // Emit deprecation warning if the static fn carries @deprecated.
                    if let Some(msg) = deprecation_message(&matched_fn.annotations) {
                        emit_deprecation_warning(
                            "static function",
                            &symbol,
                            msg,
                            expr.span,
                            diagnostics,
                        );
                    }
                    let result_type = match instantiate_call_return_type(
                        matched_fn, &symbol, &arg_types, expr.span,
                    ) {
                        Ok(result_type) => result_type,
                        Err(diagnostic) => return make_poison_literal(diagnostics, diagnostic),
                    };
                    build_user_function_call_expr(&symbol, compiled_args, result_type)
                }
                OverloadResolution::Ambiguous(candidates) => {
                    let candidate_sigs: Vec<String> =
                        candidates.iter().map(|f| format_fn_signature(f)).collect();
                    // Anti-cascade (task-448/task-1912/task-1921): poison to suppress cascade.
                    make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!(
                            "ambiguous static-fn call: {} candidates match {}({}): {}",
                            candidates.len(),
                            symbol,
                            arg_types
                                .iter()
                                .map(|t| format!("{}", t))
                                .collect::<Vec<_>>()
                                .join(", "),
                            candidate_sigs.join(", ")
                        ))
                        .with_label(DiagnosticLabel::new(expr.span, "ambiguous call")),
                    )
                }
                OverloadResolution::NoMatch(_) | OverloadResolution::NoUserFunctions => {
                    // The namespaced fn was either never registered (unknown trait /
                    // unknown method / instance-method-only) or registered but the
                    // provided argument types don't match any overload.
                    //
                    // Produce a refined message using scope.trait_members when available
                    // (populated in entity bodies; empty in function-body scopes).
                    let detail =
                        if let Some(members) = scope.trait_members.get(trait_name.as_str()) {
                            if members.contains(method.as_str()) {
                                // Member is known but was not registered as a static fn —
                                // it has a self receiver (instance method).
                                format!(
                                    "trait '{}' member '{}' requires a receiver; \
                                     to call it on an object use: obj.({}::{})(…)",
                                    trait_name, method, trait_name, method
                                )
                            } else {
                                // Trait is known but has no member with this name.
                                format!(
                                    "trait '{}' has no static function '{}'",
                                    trait_name, method
                                )
                            }
                        } else {
                            // Trait not found in scope (or scope has no trait_members).
                            format!(
                                "unknown trait-static function '{}::{}'",
                                trait_name, method
                            )
                        };
                    // Anti-cascade (task-448/task-1912/task-1921): poison to suppress cascade.
                    make_poison_literal(
                        diagnostics,
                        Diagnostic::error(detail)
                            .with_label(DiagnosticLabel::new(expr.span, "unknown static function")),
                    )
                }
            }
        }
        reify_ast::ExprKind::Undef => CompiledExpr::literal(Value::Undef, Type::Error),
        reify_ast::ExprKind::VariantConstruct { name, fields } => {
            // Compile each field's value expression here (the recursion context
            // — scope/functions/guards — lives in this module); the field-set /
            // payload-type checking and Value::Enum assembly is delegated to
            // `variant_construct` (task δ #3942).
            let compiled_fields: Vec<(String, CompiledExpr)> = fields
                .iter()
                .map(|(field_name, field_expr)| {
                    (
                        field_name.clone(),
                        compile_expr_guarded(
                            field_expr,
                            scope,
                            enum_defs,
                            functions,
                            diagnostics,
                            current_guard,
                            lambda_counter,
                        ),
                    )
                })
                .collect();
            crate::variant_construct::compile_variant_construct(
                name,
                &compiled_fields,
                enum_defs,
                expr.span,
                diagnostics,
                expected_type,
            )
        }
        reify_ast::ExprKind::InterpolatedString(parts) => {
            // Render-then-concat fold (PRD §3 + §9.1).
            //
            // Each Hole is wrapped in __interp_render (std::__interp_render) so
            // that ANY Value maps to String before the String+String concat.
            // Without the render step, String + non-String falls through
            // eval_add to Value::Undef (reify-expr/src/lib.rs:2718).
            let part_exprs: Vec<CompiledExpr> = parts
                .iter()
                .map(|part| match part {
                    reify_ast::StringPart::Literal(s) => {
                        CompiledExpr::literal(Value::String(s.clone()), Type::String)
                    }
                    reify_ast::StringPart::Hole(e) => {
                        let compiled = compile_expr_guarded(
                            e,
                            scope,
                            enum_defs,
                            functions,
                            diagnostics,
                            current_guard,
                            lambda_counter,
                        );
                        let content_hash = ContentHash::of(&[TAG_FUNCTION_CALL])
                            .combine(ContentHash::of_str("std::__interp_render"))
                            .combine(compiled.content_hash);
                        CompiledExpr {
                            kind: CompiledExprKind::FunctionCall {
                                function: ResolvedFunction {
                                    name: "__interp_render".to_string(),
                                    qualified_name: "std::__interp_render".to_string(),
                                },
                                args: vec![compiled],
                            },
                            result_type: Type::String,
                            content_hash,
                        }
                    }
                })
                .collect();

            // No-seed left fold: first part seeds acc, then concat the rest.
            // A single-hole "{x}" lowers to render(x) with no spurious "" +.
            let mut iter = part_exprs.into_iter();
            match iter.next() {
                // Defensive: the parser always emits ≥1 part for InterpolatedString
                // (empty `""` stays ExprKind::StringLiteral), so this is unreachable
                // in practice.
                None => CompiledExpr::literal(Value::String(String::new()), Type::String),
                Some(first) => iter.fold(first, |acc, next| {
                    CompiledExpr::binop(BinOp::Add, acc, next, Type::String)
                }),
            }
        }
    }
}

// ── compiler-type-hygiene ε1 step-2: extracted shared fall-through tail ────

/// Collection-aggregation dispatch (`count`/`sum`/`keys`/`values`) or the
/// generic "member access not yet supported" poison — the residual tail
/// reached by every `MemberAccess` receiver-type arm once its own
/// special-cased handling has been exhausted.
///
/// Extracted verbatim (compiler-type-hygiene ε1 step-2, PRD
/// docs/prds/v0_6/compiler-type-hygiene.md §7.4) from the former if-chain's
/// final branch so the upcoming exhaustive `match &compiled_obj.result_type`
/// (step-6) can point every plain `Type` variant — and the residual
/// fall-through from the `TypeParam`/datum/feature handlers — at ONE named
/// function. NO control-flow or message change from the pre-extraction
/// behaviour.
///
/// Deliberately NOT hoisted ahead of the type-directed dispatch: the
/// collection-aggregation check is name-directed but NOT order-independent
/// — `structRef.count` / `traitObj.count` / a non-`ValueRef` `typeParam.count`
/// must keep resolving via their own arms (StructureMemberNotFound /
/// projection / poison), not the receiver-agnostic `Type::Int` arm below.
/// Every caller reaches this function only as its OWN residual, preserving
/// that precedence.
fn member_access_aggregation_or_unsupported(
    compiled_obj: CompiledExpr,
    member: &str,
    span: reify_core::SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    if COLLECTION_AGGREGATION_MEMBERS.contains(&member) {
        // Anti-cascade consumer (task-448 / task-1921 S4): if the object
        // is already poisoned, propagate via propagate_poison() (a
        // Literal node) rather than emitting a dead MethodCall that
        // downstream passes could try to evaluate.  This is a consumer
        // propagating an existing poison — NOT a new producer — so
        // make_poison_literal does not apply (no new diagnostic is
        // pushed).  Cross-reference: module-header policy.
        if compiled_obj.result_type.is_error() {
            return propagate_poison();
        }
        // Infer result type from method and object type.
        //
        // Wrong-receiver arms (ds-sentinel L4, task #4649): when the receiver
        // is not the correct collection type for the aggregation member, emit a
        // Severity::Error diagnostic and return Type::Error (anti-cascade poison).
        // The incoming-poison short-circuit at :3674 guarantees this fires at
        // most once per site (never double-fires on an already-poisoned receiver).
        let result_type = match member {
            // `count` is intentionally receiver-agnostic: it returns Type::Int for
            // any collection receiver (List, Map, or sub-instance list) and is
            // polymorphic by design. The forall-count synthesis path (which builds
            // collection sizes over structure subs) relies on this arm being
            // unconditional. Wrong-receiver poisoning is not applied here — task
            // #4649's guard covers sum/keys/values only. If a genuinely non-collection
            // receiver reaches this arm, the incoming-poison short-circuit at the top
            // of this block has already filtered Type::Error objects, so any concrete
            // type here is either a real collection or a type that may become one at
            // runtime (e.g. a TraitObject whose concrete kind is unknown statically).
            "count" => Type::Int,
            "sum" => match &compiled_obj.result_type {
                Type::List(inner) => (**inner).clone(),
                _ => make_poison_type(
                    diagnostics,
                    Diagnostic::error(format!(
                        "'.sum' requires a List receiver, but got {}",
                        compiled_obj.result_type
                    ))
                    .with_label(DiagnosticLabel::new(
                        span,
                        "wrong receiver type for aggregation",
                    ))
                    .with_code(DiagnosticCode::AggregationReceiverNotCollection),
                ),
            },
            "keys" => match &compiled_obj.result_type {
                Type::Map(k, _) => Type::List(k.clone()),
                _ => make_poison_type(
                    diagnostics,
                    Diagnostic::error(format!(
                        "'.keys' requires a Map receiver, but got {}",
                        compiled_obj.result_type
                    ))
                    .with_label(DiagnosticLabel::new(
                        span,
                        "wrong receiver type for aggregation",
                    ))
                    .with_code(DiagnosticCode::AggregationReceiverNotCollection),
                ),
            },
            "values" => match &compiled_obj.result_type {
                Type::Map(_, v) => Type::List(v.clone()),
                _ => make_poison_type(
                    diagnostics,
                    Diagnostic::error(format!(
                        "'.values' requires a Map receiver, but got {}",
                        compiled_obj.result_type
                    ))
                    .with_label(DiagnosticLabel::new(
                        span,
                        "wrong receiver type for aggregation",
                    ))
                    .with_code(DiagnosticCode::AggregationReceiverNotCollection),
                ),
            },
            // task-2066 amend: this arm is structurally unreachable today — the outer
            // `if COLLECTION_AGGREGATION_MEMBERS.contains(...)` guard constrains `member`
            // to one of count/sum/keys/values, each of which has an explicit arm above.
            // `debug_assert!(false, ...)` panics in debug/test builds to detect drift
            // between the const and this match early; in release builds we fall back to an
            // error diagnostic + Type::Error (anti-cascade policy) rather than an ICE.
            // If you extend COLLECTION_AGGREGATION_MEMBERS, add a matching arm here.
            _ => {
                debug_assert!(
                    false,
                    "COLLECTION_AGGREGATION_MEMBERS restricts member to \
                     count/sum/keys/values; extend the inner match when you extend the const"
                );
                make_poison_type(
                    diagnostics,
                    Diagnostic::error(format!(
                        "internal: unknown aggregation member '{}'; \
                         expected one of count/sum/keys/values",
                        member
                    ))
                    .with_label(DiagnosticLabel::new(span, "unknown aggregation member")),
                )
            }
        };
        CompiledExpr::method_call(compiled_obj, member.to_string(), vec![], result_type)
    } else {
        // Already-poisoned short-circuit: root-cause error was reported
        // at the producer site, so we do not push a new diagnostic here.
        // Use propagate_poison() — the no-assert consumer helper — per
        // the policy described in the module header.
        if compiled_obj.result_type.is_error() {
            return propagate_poison();
        }
        // Anti-cascade (task-448/task-1921/task-1969): by-construction
        // invariant — make_poison_literal pushes the diagnostic and
        // returns the poison literal in one call.
        make_poison_literal(
            diagnostics,
            Diagnostic::error(format!("member access not yet supported: .{}", member))
                .with_label(DiagnosticLabel::new(span, "unsupported")),
        )
    }
}
/// The fn-body declaration-order rule (task #5494, PRD stdlib-namespace D-8).
///
/// A free fn's body and param defaults compile in source order, interleaved
/// with structure templates, so they may use a module-local `structure def`'s
/// template — by constructor or by member access — only if it is declared
/// ABOVE the fn. `Some` names the violation when `name` is in the scope's
/// [`CompilationScope::unavailable_local_template_names`]; `None` for every
/// other name, and always for scopes that do not set that field (entity,
/// trait-static, assoc-fn).
///
/// Whether the message is true depends on the writer; see
/// [`CompilationScope::unavailable_local_template_names`].
fn later_declared_structure_error(
    scope: &CompilationScope,
    name: &str,
    span: reify_core::SourceSpan,
) -> Option<Diagnostic> {
    let unavailable = scope
        .unavailable_local_template_names
        .is_some_and(|names| names.contains(name));
    unavailable.then(|| {
        Diagnostic::error(format!(
            "structure '{name}' is declared after this function; \
             move `structure def {name}` above it"
        ))
        .with_code(DiagnosticCode::StructureDeclaredAfterFunction)
        .with_label(DiagnosticLabel::new(
            span,
            "structure declared later in the file",
        ))
    })
}

/// `FnDefaultNotYetAvailable` for a call to `name` that would pad (by the
/// shared [`crate::type_compat::provided_prefix_admits_padding`]) if only a
/// candidate's pending defaults were compiled: the candidate IS a pending
/// overload's stub ([`CompilationScope::fns_with_pending_defaults`]), and every
/// param the call omits is one of that overload's pending defaulted params.
/// `None` otherwise — in particular when an omitted param declares no default
/// at all, so `NoMatchingOverload` stands.
fn pending_default_error(
    scope: &CompilationScope,
    name: &str,
    named_candidates: &[&CompiledFunction],
    arg_types: &[Type],
    span: reify_core::SourceSpan,
) -> Option<Diagnostic> {
    let pending = scope.fns_with_pending_defaults?;
    let provided = arg_types.len();
    let param = named_candidates
        .iter()
        .filter(|cand| cand.params.len() == cand.param_defaults.len())
        .filter(|cand| crate::type_compat::provided_prefix_admits_padding(cand, arg_types))
        .find_map(|cand| {
            let pending_params = pending.defaulted_params_of(cand)?;
            let omitted: Vec<&String> = cand.params[provided..]
                .iter()
                .zip(&cand.param_defaults[provided..])
                .filter(|(_, default)| default.is_none())
                .map(|((param, _), _)| param)
                .collect();
            omitted
                .iter()
                .all(|param| pending_params.contains(*param))
                .then(|| omitted.first().copied())
                .flatten()
        })?;
    Some(
        Diagnostic::error(format!(
            "function '{name}' param '{param}' default is not available here: it uses a \
             same-module structure, so only free fns and structures declared below \
             `fn {name}` may omit it; fields, trait-static fns and ambient defaults must \
             pass it explicitly"
        ))
        .with_code(DiagnosticCode::FnDefaultNotYetAvailable)
        .with_label(DiagnosticLabel::new(
            span,
            "omitted default not available here",
        )),
    )
}

// ── compiler-type-hygiene ε1 step-4: named per-kind handlers ───────────────

/// The member read `compiled_obj.member`, typed by the receiver's type.
///
/// Called by the `MemberAccess` arm of `compile_expr_guarded_with_expected_inner`
/// after its name-directed pre-pass, and by the source-unit mode for a receiver
/// that is not a path.
fn member_access_by_receiver_type(
    compiled_obj: CompiledExpr,
    member: &str,
    scope: &CompilationScope,
    span: reify_core::SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    // ── compiler-type-hygiene ε1 step-6: exhaustive receiver-type match ─
    //
    // THE RESHAPE (PRD docs/prds/v0_6/compiler-type-hygiene.md §7.4 /
    // decision 8, INV-COMP-1). ONE exhaustive `match &compiled_obj
    // .result_type` over all 39 `Type` variants, deliberately with NO
    // `_` arm: a future 40th variant makes this fail to compile,
    // forcing its author to make an explicit MemberAccess decision
    // instead of silently inheriting the poison tail.
    //
    // The four special-receiver arms below partition a set of 11
    // variants that is DISJOINT from the 28-variant tail arm (and from
    // each other) — every `Type` variant appears in EXACTLY one arm —
    // so, unlike the pre-step-6 if-chain, arm order cannot change
    // which handler fires. That disjointness is also why the former
    // `!compiled_obj.result_type.is_error()` guards ahead of the
    // StructureRef/TraitObject and TypeParam checks are dropped here:
    // they are subsumed by exhaustiveness — `Type::Error` is its own
    // discriminant, grouped into the tail arm below, so an
    // already-poisoned receiver can no longer reach a special handler
    // at all. It always lands on `member_access_aggregation_or_
    // unsupported`, whose own `is_error()` short-circuit (unchanged
    // since step-2) propagates the poison exactly as before.
    //
    // Each handler's OWN doc comment (below) documents the
    // intra-handler precedence it preserves verbatim from the
    // pre-extraction if-chain (e.g. purpose-subject reflection running
    // before StructureInstance projection inside
    // `member_access_on_structure_like`).
    //
    // Collection-aggregation (`count`/`sum`/`keys`/`values`) is
    // deliberately NOT its own arm and NOT hoisted ahead of this
    // match: it is name-directed but NOT order-independent across
    // receiver KINDS — `structRef.count` / `traitObj.count` / a
    // non-ValueRef `typeParam.count` must keep resolving via their own
    // handler (StructureMemberNotFound / projection / poison), not
    // the receiver-agnostic `Type::Int` arm inside the tail. So it
    // stays the shared residual: the 28 plain variants below map to
    // it directly, and the 3 fall-through handlers (TypeParam
    // non-ValueRef, datum non-projection-member, feature
    // aggregation-member) delegate to it internally as their own
    // residual.
    match &compiled_obj.result_type {
        Type::StructureRef(_) | Type::TraitObject(_) => {
            member_access_on_structure_like(compiled_obj, member, scope, span, diagnostics)
        }
        Type::TypeParam(_) => {
            member_access_on_type_param(compiled_obj, member, scope, span, diagnostics)
        }
        Type::Axis | Type::Plane | Type::Frame(_) | Type::Direction | Type::Point { .. } => {
            member_access_on_datum(compiled_obj, member, span, diagnostics)
        }
        Type::Geometry | Type::Selector(_) | Type::AnySelector => {
            member_access_on_feature(compiled_obj, member, span, diagnostics)
        }
        // The remaining 28 variants carry no special MemberAccess
        // receiver-type semantics: collection-aggregation members
        // (count/sum/keys/values) resolve here, and every other
        // member is the generic unsupported-member poison.
        // `Type::Error` is included here (not a fifth special arm) —
        // see the module note above for why that is behavior-neutral.
        Type::Bool
        | Type::Int
        | Type::String
        | Type::Scalar { .. }
        | Type::Enum(_)
        | Type::List(_)
        | Type::Set(_)
        | Type::Map(_, _)
        | Type::Keyed(_)
        | Type::Option(_)
        | Type::Function { .. }
        | Type::Field { .. }
        | Type::Feature
        | Type::Vector { .. }
        | Type::Tensor { .. }
        | Type::Complex(_)
        | Type::Orientation(_)
        | Type::Transform(_)
        | Type::AffineMap(_)
        | Type::Range(_)
        | Type::BoundingBox
        | Type::ScalarParam(_)
        | Type::Matrix { .. }
        | Type::Error
        | Type::Union(_)
        | Type::Relation
        | Type::Applied { .. }
        | Type::Projection { .. } => {
            member_access_aggregation_or_unsupported(compiled_obj, member, span, diagnostics)
        }
    }
}

/// `<receiver>.<member>` where the receiver's static type is
/// `Type::StructureRef` or `Type::TraitObject`.
///
/// Runs purpose-subject reflection (task-2181) FIRST — its inner guard
/// requires `Type::StructureRef(_)` specifically, so for a `TraitObject`
/// receiver it is a no-op and control falls straight through to task 3540
/// (SIR-α) `StructureInstance` field projection, which handles both
/// `StructureRef` and `TraitObject` receivers uniformly. Every path through
/// this function returns; the trailing `unreachable!` only guards the
/// impossible case where a caller invokes this fn for a non-matching
/// receiver type.
fn member_access_on_structure_like(
    compiled_obj: CompiledExpr,
    member: &str,
    scope: &CompilationScope,
    span: reify_core::SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    // ── Purpose-subject member access (task-2181) ──────────────────────
    //
    // Trigger: compiled_obj is a ValueRef whose entity stamp equals the
    // current scope's entity name (= the purpose name) AND its type is
    // StructureRef(_) AND we are NOT in entity scope.
    //
    // The `!scope.is_entity_scope` guard prevents misfiring in entity
    // bodies: `param material : Material` in a structure registers
    // `material` as Type::StructureRef("Material") when Material is a
    // known structure name.  Without the guard, `material.density` in a
    // structure constraint would silently emit
    // `ValueRef(entity_name, "density")` — a cell that doesn't exist —
    // rather than the correct "member access not yet supported" error.
    // Purpose scopes have is_entity_scope=false (traits.rs:228 uses
    // CompilationScope::new); entity scopes set is_entity_scope=true
    // (entity.rs:247).
    //
    // Combining the outer type-check with the inner ValueRef pattern into
    // a single `if let` removes a statically infallible inner match and
    // makes the control flow unambiguous — no implicit fall-through.
    //
    // Anti-cascade: this branch is placed AFTER the compile_obj call so
    // the existing `is_error()` poison short-circuit below still fires
    // for already-poisoned subjects.
    //
    // Per-param stamp invariant (task-2181 β, PRD §4.1 contract C1):
    // When a purpose param identifier (e.g. `subject`) is accessed as
    // `subject.mass`, the member-ref compiles to a ValueCellId whose
    // entity stamp is `format!("{}::{}", purpose_name, param_name)` —
    // e.g. `"lightweight::subject"`. This makes each param's refs
    // disjoint even in multi-param purposes. `activate_purpose` (task β)
    // remaps each per-param stamp to the bound entity_ref via a per-param
    // `remap_entity(format!("{}::{}", purpose_name, param.name), entity_ref)`
    // loop; task γ adds `activate_purpose_with_bindings` for independent
    // per-param entity bindings.
    //
    // The `let Some(param_root) = scope.purpose_param_root(&id.member)` conjunct
    // guards forward-compatibility for task δ (let-bindings in purpose bodies):
    // future lets will register via `scope.register` with the same
    // entity_name, but NOT via `register_purpose_param`, so they will
    // NOT trigger this branch and will instead fall through to the
    // normal member-access path. Binding `param_root` directly in the guard
    // eliminates the duplicate lookup that was previously needed inside the
    // `else` branch below (reviewer suggestion code_reuse_efficiency).
    if let CompiledExprKind::ValueRef(ref id) = compiled_obj.kind
        && matches!(&compiled_obj.result_type, Type::StructureRef(_))
        && id.entity == scope.entity_name
        && !scope.is_entity_scope
        && let Some(param_root) = scope.purpose_param_root(&id.member)
    {
        if PURPOSE_REFLECTIVE_AGGREGATION_MEMBERS.contains(&member) {
            // Reflective-aggregation placeholder (task-2289).
            //
            // Emits the marker variant `PurposeReflectiveAggregation`,
            // which `Engine::activate_purpose` (in
            // `crates/reify-eval/src/engine_purposes.rs`) walks and
            // replaces with a populated `ListLiteral` of `ValueRef`s
            // built from `CompiledPurpose.resolved_queries`. For the
            // currently-resolved `params` query that yields the bound
            // entity's param cells, flipping `forall p in
            // subject.params: determined(p)` from a vacuous-true
            // result to a real check. For `geometric_params`/
            // `material_params` the activation walk currently emits an
            // empty list (no resolved query — task-1904 follow-up
            // territory), preserving today's vacuous-true behaviour.
            //
            // The compile-time placeholder element type stays
            // `List<Real>`; activation refines each element's
            // `result_type` from the looked-up `ValueCellNode.cell_type`.
            //
            // See `docs/notes/purpose-reflective-aggregation.md` for the
            // full rationale and the §8 acceptance test in
            // `crates/reify-eval/tests/purpose_activation.rs`.
            return CompiledExpr::purpose_reflective_aggregation(
                id.member.clone(),
                member.to_string(),
                Type::List(Box::new(Type::dimensionless_scalar())),
            );
        } else {
            // Regular member access (e.g., `subject.mass`):
            //   - Emit a ValueRef whose entity stamp equals the purpose
            //     name (= scope.entity_name).  At activation time,
            //     `activate_purpose` calls `remap_entity(purpose_name,
            //     entity_ref)` which rewrites this ref to
            //     `ValueCellId(entity_ref, member)` — exactly the bound
            //     entity's member cell.
            //   - Concrete-subject validation (task-2200): when the subject
            //     type is a named structure (not the generic "Structure"
            //     wildcard) and template_registry is available, verify that
            //     `member` is declared in the template (value_cells, ports,
            //     or sub_components).  If not found in any, emit
            //     "has no member" and return a Type::Error poison so
            //     downstream checks (e.g., `subject.bogus > 0`) do not
            //     cascade.  Port/sub members fall through to the existing
            //     CompiledExpr::value_ref emit — their type resolution is a
            //     separate follow-up task.
            //   - Wildcard path: when entity_kind == "Structure" or registry
            //     lookup fails (no template by that name), fall through
            //     silently — the generic form binds at activation time and
            //     has no static template to validate against.
            //   - Belt-and-braces: `struct_name != WILDCARD_STRUCTURE_KIND` makes
            //     the wildcard-skip intent explicit even though a registry miss
            //     (no template named "Structure") would also fall through.
            //     Both guards are intentional: the name guard protects
            //     against a hypothetical future stdlib "Structure" template;
            //     the registry-miss guard covers other unregistered wildcard
            //     kinds (e.g., "Occurrence").
            //   - Type::dimensionless_scalar() is a compile-time fallback; member-type
            //     resolution (e.g., Length vs. Mass) is a separate
            //     follow-up task and is NOT addressed here.
            let struct_name = match &compiled_obj.result_type {
                Type::StructureRef(name) => name.clone(),
                _ => unreachable!("outer guard ensures StructureRef"),
            };
            if struct_name != WILDCARD_STRUCTURE_KIND
                && let Some(registry) = scope.template_registry
                && let Some(template) = registry.get(struct_name.as_str())
            {
                // Accept members from value_cells, ports, or sub_components.
                // Port/sub members are valid member kinds even if their type
                // resolution is not yet implemented — only truly undeclared
                // names get a "has no member" diagnostic.
                let member_known = template_has_member(template, member);
                if !member_known {
                    return make_poison_literal(
                        diagnostics,
                        Diagnostic::error(format!(
                            "structure '{}' has no member '{}'",
                            struct_name, member
                        ))
                        .with_label(DiagnosticLabel::new(span, "unknown member"))
                        .with_code(DiagnosticCode::StructureMemberNotFound),
                    );
                }
                // E_PRIV_MEMBER_ACCESS (task #3978 δ): a purpose subject is an
                // external view of the bound structure, so accessing a priv
                // member through it is gated exactly like an external
                // `obj.member` dot-access (sibling check at the StructureRef
                // branch). The wildcard "Structure" subject is already excluded
                // by the enclosing `struct_name != WILDCARD_STRUCTURE_KIND` guard.
                //
                // The verdict AND its rendering both come from the single
                // member-shape authority (task #5424, C1-iv): this site decides
                // only what to DO with a `PrivateMember` error, never what
                // counts as one. `resolve_hop` maps an unknown member to
                // `UnknownMember` and a wildcard / registry-miss / trait-object
                // receiver to `Indeterminate`, so neither is treated as priv —
                // identical to the helper this replaced.
                if let Err(err @ member_path::MemberPathError::PrivateMember { .. }) =
                    member_path::resolve_hop(&compiled_obj.result_type, member, scope)
                    && let Some(diagnostic) = err.to_diagnostic(span)
                {
                    return make_poison_literal(diagnostics, diagnostic);
                }
            }
            // Per-param stamp: encode `purpose_name::param_name` as the entity
            // so each param's refs are disjoint (task-2181 β, PRD §4.1 C1).
            // `param_root` is already bound by the outer `if let` guard's
            // `let Some(param_root) = scope.purpose_param_root(&id.member)`
            // conjunct — no second lookup or `.expect()` needed.
            let stamp_entity = format!("{}::{}", id.entity, param_root);
            let member_id = ValueCellId::new(&stamp_entity, member);
            // W5 (task #4629): both wildcard "Structure" subjects AND concrete
            // named purpose params use TypeParam("StructureMember").  Per-member type
            // resolution is a separate task for both cases — concrete params cannot
            // resolve their member types at compile time either.  TypeParam triggers
            // the comparison guard's TypeParam early-return
            // (emit_comparison_operand_diagnostics lines 353-357), silencing spurious
            // dimension mismatches like `subject.a - subject.b > 0mm` where the member
            // is actually a Length (valid) but types as Real under the dimensionless
            // fallback.  Using dimensionless_scalar() for concrete params (the previous
            // approach) caused false-positive DimensionMismatch errors after the B2
            // suppression was removed.
            return CompiledExpr::value_ref(
                member_id,
                Type::TypeParam("StructureMember".to_string()),
            );
        }
    }
    // ── End purpose-subject member access ──────────────────────────────

    // ── task 3540 (SIR-α): StructureInstance field projection ──────────
    //
    // Handler esc-3540-182 (A): when the object resolves to a
    // structure/trait-typed value, `.member` projects the field out of
    // the runtime `Value::StructureInstance`. This is the entity-scope
    // member-access path for chains like
    // `self.primary.material.youngs_modulus` — `self.primary.material`
    // already resolves (via the `self.sub.member` branch above) to a
    // value-ref whose runtime value is a `Value::StructureInstance`
    // (the structure-def param/let default lowered by the
    // StructureInstanceCtor path). Reuse `IndexAccess` with a
    // string-literal key (handler (A)(1) — no new CompiledExprKind);
    // the eval-side IndexAccess arm reads `fields[member]`.
    //
    // (A)(2) member-Type resolution: for a concrete `StructureRef`,
    // resolve the declared field type from the structure-def template
    // in `scope.template_registry` (esc-3540-177-threaded). For a
    // `TraitObject` the concrete runtime type is not statically known
    // (traits are not in `template_registry`); fall back to `Type::dimensionless_scalar()`
    // — a permissive, non-poison type so the chain neither cascades nor
    // is rejected. The runtime `Value` is whatever the field actually
    // holds (e.g. a `Value::Scalar`), independent of this static type.
    //
    // The poison short-circuit must run first so an already-errored
    // object propagates rather than being treated as a structure.
    if !compiled_obj.result_type.is_error()
        && let Type::StructureRef(struct_name) | Type::TraitObject(struct_name) =
            &compiled_obj.result_type
    {
        // task 5494: a fn-body receiver typed as a same-module structure declared
        // BELOW the fn has no template yet. Checked BEFORE the permissive
        // registry-miss fallback and the datum/priv branches below, so a `priv`
        // member of a later-declared structure is never silently readable.
        if matches!(&compiled_obj.result_type, Type::StructureRef(_))
            && let Some(diagnostic) = later_declared_structure_error(scope, struct_name, span)
        {
            return make_poison_literal(diagnostics, diagnostic);
        }
        // Split the lookup so we can distinguish "member present", "struct unknown",
        // and "struct known but member absent" (ds-sentinel L4, task #4649).
        let template = scope
            .template_registry
            .and_then(|r| r.get(struct_name.as_str()));
        let resolved = template.and_then(|t| {
            t.value_cells
                .iter()
                .find(|vc| vc.id.member == *member)
                .map(|vc| vc.cell_type.clone())
        });

        // Poison only when: (1) receiver is concrete StructureRef, (2) struct IS
        // in the registry, (3) struct_name is not the wildcard sentinel, AND
        // (4) member is absent from value_cells, ports, AND sub_components.
        //
        // `template_has_member` is the single source of truth for membership
        // across all three categories, shared with the purpose-subject sibling at
        // :3374-3394 (via `template_has_member`) so a future member-kind addition
        // updates both paths atomically (ds-sentinel L4, task #4649).
        //
        // NOTE: even for a "known" port/sub name, `resolved` (value_cells only)
        // will be None and `member_type` falls back to `dimensionless_scalar()` via
        // the `unwrap_or` below — a permissive non-poison type, preserving the
        // existing runtime behaviour (StructureInstanceData.fields excludes
        // ports/subs, so the access returns `Value::Undef` at runtime regardless).
        //
        // TraitObject (struct not in registry) and registry-miss keep the
        // permissive dimensionless fallback byte-for-byte to preserve TraitObject
        // behaviour and avoid false positives (ds-sentinel L4, task #4649).
        //
        // The `struct_name != WILDCARD_STRUCTURE_KIND` guard mirrors the explicit
        // skip in the purpose-subject sibling at :3370 — belt-and-braces against a
        // hypothetical future stdlib "Structure" template entering the registry.
        let member_known = template.is_some_and(|t| template_has_member(t, member));
        // ── geometric-relations η: intrinsic self-datum on a sub ref ──
        //
        // An intrinsic self-datum projection on a sub-instance ref
        // (`a.frame`, `a.origin`, `a.xy_plane`, …): origin/frame/x/y/z/
        // *_plane are NOT declared members of the sub's structure, but
        // every `StructureRef` carries the intrinsic identity-frame datums
        // (the datum_projection `StructureRef` arm, η step-6). Resolve the
        // codomain via that table and lower to the SAME cross-sub datum-
        // access shape a declared member uses below (`IndexAccess { ValueRef
        // (sub), Literal(String(member)) }`) — the node `reify-eval`'s
        // `decode_operand` decodes as a sub datum and the relate-solve
        // grounds/places against (e.g. `ground(a)` → `fasten(a.frame,
        // self.frame)`). Placed BEFORE the "no member" poison so an
        // intrinsic datum is accepted; a user-declared member of the same
        // name still shadows (`member_known` is true → this is skipped and
        // the declared-member path runs). TraitObject receivers do not
        // match the `StructureRef` arm → `Unavailable` → unchanged.
        if !member_known
            && let DatumProjectionResolution::Resolved(datum_type) =
                datum_projection_result_type(&compiled_obj.result_type, member)
        {
            let key = CompiledExpr::literal(Value::String(member.to_string()), Type::String);
            return CompiledExpr::index_access(compiled_obj, key, datum_type);
        }
        // E_PRIV_MEMBER_ACCESS (task #3978 δ; guarded/port members task #5171):
        // a `priv` member (priv param / priv sub / priv port, including a priv
        // param nested in a `guarded_groups[]` block) is hidden from external
        // dot-access. Only a concrete `StructureRef` reaches a known template
        // here; `self.member` and bare-name internal references are resolved
        // by the earlier self/entity-scope branch (~:3106) and never reach
        // this point, so this gates exactly the external `obj.member` access.
        // Deliberately placed BEFORE the StructureMemberNotFound check below:
        // a priv guarded-block member is NOT `member_known` (`template_has_member`
        // doesn't scan `guarded_groups`), so without this ordering
        // StructureMemberNotFound would fire first and the priv gate below
        // would never be reached (task #5171). This is a no-op reorder for
        // every OTHER priv member kind (top-level param / sub / port): those
        // are already `member_known`, so StructureMemberNotFound never fired
        // for them regardless of order.
        //
        // The verdict and its rendering both come from the single member-shape
        // authority (task #5424, C1-iv). The two explicit guards below are kept
        // even though `resolve_hop` would independently answer "not priv" for
        // both (a `TraitObject` receiver → `Indeterminate(TraitObjectReceiver)`,
        // the wildcard → `Indeterminate(WildcardStructure)`): they document the
        // ordering contract at this site rather than delegating it.
        if matches!(&compiled_obj.result_type, Type::StructureRef(_))
            && struct_name.as_str() != WILDCARD_STRUCTURE_KIND
            && let Err(err @ member_path::MemberPathError::PrivateMember { .. }) =
                member_path::resolve_hop(&compiled_obj.result_type, member, scope)
            && let Some(diagnostic) = err.to_diagnostic(span)
        {
            return make_poison_literal(diagnostics, diagnostic);
        }
        if !member_known
            && matches!(&compiled_obj.result_type, Type::StructureRef(_))
            && struct_name.as_str() != WILDCARD_STRUCTURE_KIND
            && template.is_some()
        {
            return make_poison_literal(
                diagnostics,
                Diagnostic::error(format!(
                    "structure '{struct_name}' has no member '{member}'"
                ))
                .with_label(DiagnosticLabel::new(span, "unknown member"))
                .with_code(DiagnosticCode::StructureMemberNotFound),
            );
        }

        let member_type = resolved.unwrap_or(Type::dimensionless_scalar());
        let key = CompiledExpr::literal(Value::String(member.to_string()), Type::String);
        return CompiledExpr::index_access(compiled_obj, key, member_type);
    }

    // Defensive fallback (reviewer amendment, robustness): every path above
    // returns, so this is unreachable today — but reachability depends on
    // the SIR-α block's guard above (`!is_error() && StructureRef |
    // TraitObject`) staying unconditionally true whenever the caller invokes
    // this fn, which holds only because the caller (the exhaustive
    // `match &compiled_obj.result_type` in `compile_expr_guarded`) never
    // dispatches here for anything else. That invariant is implicit rather
    // than enforced by the type system, so a future edit narrowing the
    // guard above could silently make this reachable. `debug_assert!`
    // surfaces that drift loudly in debug/test builds (mirroring the
    // analogous drift-guard in `member_access_aggregation_or_unsupported`,
    // step-2); the release fallback degrades to the shared poison tail
    // rather than panicking (ICE), consistent with the module's
    // anti-cascade policy of poisoning instead of crashing on an
    // unexpected receiver.
    debug_assert!(
        false,
        "member_access_on_structure_like called with a receiver that is neither \
         StructureRef nor TraitObject: {:?}",
        compiled_obj.result_type
    );
    member_access_aggregation_or_unsupported(compiled_obj, member, span, diagnostics)
}

/// `<param>.<member>` where the receiver's static type is a still-unresolved
/// `Type::TypeParam` (the pre-monomorphization L2 path, task 4596).
///
/// Returns `TypeParamMemberNotInBound` or a flat `ValueRef` when the receiver
/// is itself a `ValueRef`; otherwise (a nested, non-`ValueRef` expression)
/// falls through to the shared aggregation/poison tail — we cannot
/// construct the flat key without the receiver's own member name.
fn member_access_on_type_param(
    compiled_obj: CompiledExpr,
    member: &str,
    scope: &CompilationScope,
    span: reify_core::SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    // ── Type::TypeParam member access (task 4596) ───────────────────────
    //
    // `<param>.<member>` where the receiver is a still-unresolved
    // `Type::TypeParam(param_name)` (the un-monomorphized L2 path).
    //
    // α's monomorphization rewrite handles the post-resolve StructureRef
    // path via the branch above; this branch handles the pre-resolve path
    // inside the auto-type-param search loop.
    //
    // NODE SHAPE (critical — deviates from a naïve index_access):
    // `eval_index_access` (reify-expr/src/lib.rs) only projects a field
    // when the object evaluates to `Value::StructureInstance`.  Inside the
    // search loop the `seal` cell has no StructureInstance (still TypeParam)
    // and β seeds the FLAT key `ValueCellId::new(param_member, field)` —
    // NOT a StructureInstance at `ValueCellId(entity, param)`.
    // So `index_access(value_ref(seal), "thickness")` would evaluate to
    // `Undef` and the constraint would stay `Indeterminate`, failing to
    // unblock ζ.  The correct node is a FLAT
    // `value_ref(ValueCellId::new(receiver_member, member), trait_member_type)`
    // which `eval_expr ValueRef` resolves via direct `get_or_undef`, matching
    // β's per-candidate seed key exactly
    // (param_member == receiver's ValueCellId.member, per `param_type_member`
    // in auto_type_param.rs).
    //
    // SOUNDNESS CONTRACT: this branch NEVER returns a node whose
    // `result_type` is `Type::TypeParam(_)` and NEVER synthesizes a
    // permissive placeholder type.  When no bound trait declares `member`,
    // the impl-step-4 negative path below emits `TypeParamMemberNotInBound`
    // and returns a poison literal.
    let Type::TypeParam(param_name) = &compiled_obj.result_type else {
        unreachable!("member_access_on_type_param called with a non-TypeParam receiver")
    };
    // Resolve the receiver's param-member name from the compiled_obj.
    // The receiver must be a ValueRef (e.g. `ValueCellId(entity,"seal")`);
    // its `.member` is the flat-key entity component β seeds under.
    if let CompiledExprKind::ValueRef(ref receiver_id) = compiled_obj.kind {
        let receiver_member = receiver_id.member.clone();
        let bound_traits = scope
            .type_param_bounds
            .get(param_name.as_str())
            .cloned()
            .unwrap_or_default();

        // Walk bound traits to find the first one declaring `member`.
        let found_type: Option<Type> = bound_traits.iter().find_map(|trait_name| {
            scope
                .trait_member_types
                .get(trait_name.as_str())
                .and_then(|members| members.get(member))
                .cloned()
        });

        if let Some(member_type) = found_type {
            // Positive path: emit the flat ValueRef that β's per-candidate
            // ValueMap can resolve.
            return CompiledExpr::value_ref(
                ValueCellId::new(receiver_member, member.to_string()),
                member_type,
            );
        } else {
            // Negative path (step-4): no bound trait declares `member`.
            // Emit a targeted diagnostic and return a poison literal.
            // Anti-cascade: one Error + one poison (never a TypeParam
            // result_type, never a permissive placeholder).
            let bound_names = if bound_traits.is_empty() {
                format!("(no bounds on type parameter '{param_name}')")
            } else {
                bound_traits.join(", ")
            };
            return make_poison_literal(
                diagnostics,
                Diagnostic::error(format!(
                    "type parameter '{param_name}' (bound: {bound_names}) \
                     has no member '{member}': the bound trait does not declare '{member}'"
                ))
                .with_label(DiagnosticLabel::new(
                    span,
                    format!("'{member}' not declared by bound trait"),
                ))
                .with_code(DiagnosticCode::TypeParamMemberNotInBound),
            );
        }
    }
    // If the receiver is not a ValueRef (e.g. a nested expr), fall
    // through to the generic poison below — we cannot construct the
    // flat key without the receiver's member name.
    member_access_aggregation_or_unsupported(compiled_obj, member, span, diagnostics)
}

/// Shared `Resolved`/`Unavailable`/`Ambiguous` handling for a resolved datum-
/// projection member lookup, lowering to a `MethodCall` or the matching
/// typed-rejection poison.
///
/// Factored out of `member_access_on_datum` and `member_access_on_feature`
/// (reviewer amendment, code_reuse_duplication): both callers guard entry
/// with their own distinct receiver-kind condition
/// (`DATUM_PROJECTION_MEMBERS.contains` for a datum receiver;
/// `!COLLECTION_AGGREGATION_MEMBERS.contains` for a feature receiver) but,
/// once inside, resolved the projection via a byte-identical
/// `match datum_projection_result_type(...)` — the pre-ε1-step-4 code shared
/// this block once via a combined `if` guard. Keeping the resolution in ONE
/// place means a future diagnostic-message or lowering change is made once
/// instead of drifting between two copies.
fn resolve_datum_projection_or_poison(
    compiled_obj: CompiledExpr,
    member: &str,
    span: reify_core::SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    match datum_projection_result_type(&compiled_obj.result_type, member) {
        DatumProjectionResolution::Resolved(result_type) => {
            CompiledExpr::method_call(compiled_obj, member.to_string(), vec![], result_type)
        }
        DatumProjectionResolution::Unavailable => {
            // Typed rejection of a nonsense projection (e.g. `point.dir`,
            // `plane.dir`). make_poison_literal enforces the anti-cascade
            // contract (one Severity::Error diagnostic + poison literal).
            // Where an obvious redirect exists (plane.dir → .normal),
            // append it as a "; use .normal" hint so the message matches
            // the documented canonical form.
            let mut message = format!(
                "{} has no projection '.{}'",
                compiled_obj.result_type, member
            );
            if let Some(hint) =
                datum_projection_unavailable_hint(&compiled_obj.result_type, member)
            {
                message.push_str(&format!("; use {hint}"));
            }
            make_poison_literal(
                diagnostics,
                Diagnostic::error(message)
                    .with_label(DiagnosticLabel::new(span, "no such datum projection"))
                    .with_code(DiagnosticCode::DatumProjectionUnavailable),
            )
        }
        DatumProjectionResolution::Ambiguous { suggestions } => {
            // A bare directional projection that could mean several
            // members (e.g. `frame.dir`): suggest the disambiguating
            // members to write instead ("write frame.z").
            let suggested = suggestions
                .iter()
                .map(|s| format!(".{s}"))
                .collect::<Vec<_>>()
                .join(", ");
            make_poison_literal(
                diagnostics,
                Diagnostic::error(format!(
                    "ambiguous datum projection '.{}' on {}: it could be any of \
                     {} — write one of those instead (e.g. write {})",
                    member,
                    compiled_obj.result_type,
                    suggested,
                    suggestions
                        .last()
                        .map(|s| format!(".{s}"))
                        .unwrap_or_default(),
                ))
                .with_label(DiagnosticLabel::new(span, "ambiguous datum projection"))
                .with_code(DiagnosticCode::DatumProjectionAmbiguous),
            )
        }
    }
}

/// `<datum>.<member>` where the receiver's static type is a datum type
/// (`Axis`/`Plane`/`Frame`/`Direction`/`Point`) — geometric-relations β.
fn member_access_on_datum(
    compiled_obj: CompiledExpr,
    member: &str,
    span: reify_core::SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    // ── Datum-projection member access (geometric-relations β) ─────────
    //
    // `<datum>.<member>` where the receiver is a datum type
    // (Axis/Plane/Frame/Direction) — or a `Point`, which has no datum
    // projections — and `<member>` is a recognized datum-projection
    // member name (`DATUM_PROJECTION_MEMBERS`). Consults the projection
    // table (`datum_projection.rs`, the single source of truth) to
    // type-check and lower the projection per the "implicit projection
    // iff unique" rule.
    //
    // Placement: AFTER the StructureRef/TraitObject field-projection
    // branch above (a datum is neither) and BEFORE the collection-
    // aggregation / generic "member access not yet supported" fallthrough
    // below, so datum projections are resolved rather than rejected as
    // unsupported.  The receiver-type guard excludes `Type::Error`, so an
    // already-poisoned object falls through to the poison short-circuits
    // in the branches below (no double diagnostic).
    //
    // Lowering mirrors the collection-aggregation arm: a valid projection
    // becomes a `MethodCall` (method = projection name, no args); eval
    // dispatches the datum-projection method names on datum Values
    // (the projection member names are disjoint from count/sum/keys/values).
    if DATUM_PROJECTION_MEMBERS.contains(&member) {
        return resolve_datum_projection_or_poison(compiled_obj, member, span, diagnostics);
    }
    member_access_aggregation_or_unsupported(compiled_obj, member, span, diagnostics)
}

/// `<feature>.<member>` where the receiver's static type is a feature type
/// (`Geometry`/`Selector`/`AnySelector`) — geometric-relations ε.
fn member_access_on_feature(
    compiled_obj: CompiledExpr,
    member: &str,
    span: reify_core::SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledExpr {
    // ── geometric-relations ε: feature→datum projections ───────────
    //
    // The same projection block also handles *feature* receivers —
    // `Type::Geometry` (a realized solid) and `Type::Selector(_)` /
    // `Type::AnySelector` (a topology selection) — projecting them to the
    // datum their trait bundle carries (`feature.axis : Axis`,
    // `.plane : Plane`, `.point : Point3<Length>`, `.dir : Direction`;
    // design §2.2). Whereas a β *datum* receiver only enters here for a
    // recognized projection member (`DATUM_PROJECTION_MEMBERS`), a feature
    // receiver enters for *any* non-aggregation member: a geometry/selector
    // has no other member-access semantics, so every such `.member` is a
    // feature→datum projection attempt and an unrecognized one
    // (`feature.foo`) is a typed rejection (`Unavailable` →
    // `DatumProjectionUnavailable`), not a generic "unsupported" fallthrough.
    // Collection-aggregation members (`count`/`sum`/`keys`/`values`) are
    // excluded so a selector's aggregation still routes to the arm below.
    //
    // Lowering is a `MethodCall` (method = projection name, no args), the
    // same NODE shape β uses — but the *eval* is kernel-backed: a feature
    // receiver evaluates to a `Value::GeometryHandle`/`Value::Selector`, for
    // which the pure `eval_datum_projection` returns `None` (→ `Undef`), and
    // the `reify-eval` geometry_ops post-process patches the cell with the
    // resolved feature-datum bundle projection. This is distinct from β's
    // pure datum→datum `eval_datum_projection` (which fires only for an
    // `Axis`/`Plane`/`Frame`/`Direction` runtime receiver).
    if !COLLECTION_AGGREGATION_MEMBERS.contains(&member) {
        return resolve_datum_projection_or_poison(compiled_obj, member, span, diagnostics);
    }
    member_access_aggregation_or_unsupported(compiled_obj, member, span, diagnostics)
}

// ── task-4701: Expected-type pushdown α — engagement classifier (PRD §6) ─────
//
// Design note: three separate classifiers (`list_engagement`, `set_engagement`,
// `map_engagement`) are kept flat rather than collapsed into a single generic
// helper.  `map_engagement` returns `Engagement<(&Type, &Type)>` while the other
// two return `Engagement<&Type>`, so a single generic closure-based combinator
// would need an extra type parameter for a 3-line saving.  The flat explicit
// structure is self-documenting and easy to audit; β/δ can add parallel
// classifiers at the call-argument level the same way without shared generic
// machinery.

/// 3-state engagement classifier for expected-type pushdown (PRD §6, task #4701).
///
/// Each collection-literal compilation arm classifies the `expected_type` slot
/// into one of three states before deciding how to compile:
///
/// - `NotEngaged`: no expected type provided (`None`) — preserve the existing
///   default behaviour byte-for-byte (warn + `dimensionless_scalar` / `String`).
/// - `KindMismatch`: expected type provided but its collection kind does not match
///   the literal kind.  β/δ will attach a `CollectionLiteralKindMismatch` diagnostic
///   here; in α both `KindMismatch` and `NotEngaged` route to the same preserved
///   default so production (always `None`) is byte-for-byte unchanged.
/// - `Resolve(S)`: expected type provided and its kind matches — `S` carries the
///   resolved element/key/value slot(s). The arm compiles children with
///   `compile_expr_guarded_with_expected(child, Some(elem))` and, for an empty
///   literal, uses the expected element type as the result type with no warning.
#[derive(Debug, PartialEq)]
pub(crate) enum Engagement<S> {
    /// No expected type supplied — use the existing default behaviour.
    NotEngaged,
    /// Expected type supplied but kind does not match the literal (e.g. `Type::Int`
    /// for a `ListLiteral`). β/δ will attach a diagnostic; α treats as default.
    KindMismatch,
    /// Expected type supplied and kind matches; `S` holds the resolved slot(s).
    Resolve(S),
}

/// Classify `expected` against a `ListLiteral` context.
///
/// - `None` → `NotEngaged`
/// - `Some(Type::List(elem))` → `Resolve(&*elem)`
/// - `Some(_)` (non-List) → `KindMismatch`
pub(crate) fn list_engagement(expected: Option<&Type>) -> Engagement<&Type> {
    match expected {
        None => Engagement::NotEngaged,
        Some(Type::List(elem)) => Engagement::Resolve(elem.as_ref()),
        Some(_) => Engagement::KindMismatch,
    }
}

/// Classify `expected` against a `SetLiteral` context.
///
/// - `None` → `NotEngaged`
/// - `Some(Type::Set(elem))` → `Resolve(&*elem)`
/// - `Some(_)` (non-Set) → `KindMismatch`
pub(crate) fn set_engagement(expected: Option<&Type>) -> Engagement<&Type> {
    match expected {
        None => Engagement::NotEngaged,
        Some(Type::Set(elem)) => Engagement::Resolve(elem.as_ref()),
        Some(_) => Engagement::KindMismatch,
    }
}

/// Classify `expected` against a `MapLiteral` context.
///
/// - `None` → `NotEngaged`
/// - `Some(Type::Map(k, v))` → `Resolve((&*k, &*v))`
/// - `Some(_)` (non-Map) → `KindMismatch`
pub(crate) fn map_engagement(expected: Option<&Type>) -> Engagement<(&Type, &Type)> {
    match expected {
        None => Engagement::NotEngaged,
        Some(Type::Map(k, v)) => Engagement::Resolve((k.as_ref(), v.as_ref())),
        Some(_) => Engagement::KindMismatch,
    }
}

// ── end task-4701 engagement classifier ──────────────────────────────────────

// ── task-4703 δ: push-down helpers (PRD §6/§7) ───────────────────────────────

/// Returns `true` when `arg` is an empty `ListLiteral`, `SetLiteral`, or
/// `MapLiteral` (no elements/entries). Used by the FunctionCall arm push-down
/// pre-scan (zero-regression short-circuit).
fn is_empty_coll_literal(arg: &reify_ast::Expr) -> bool {
    match &arg.kind {
        reify_ast::ExprKind::ListLiteral(v) => v.is_empty(),
        reify_ast::ExprKind::SetLiteral(v) => v.is_empty(),
        reify_ast::ExprKind::MapLiteral(v) => v.is_empty(),
        _ => false,
    }
}

/// 3-state return value for [`push_down_expected_for_empty_coll`].
///
/// Encodes the three distinct outcomes of matching an empty-collection-literal
/// argument against its substituted parameter type, so the call site branches on
/// a single value instead of re-matching `(arg_kind, param_type_subst)` twice.
enum PushDownResult {
    /// The collection kind matches and all element/key/value types are concrete
    /// (no unbound `TypeParam` after substitution).  Push `param_type_subst` as
    /// the `expected_type` for the empty literal (α Resolve arm).
    Concrete(Type),
    /// The collection kind matches but an element/key/value slot still carries an
    /// unbound `TypeParam`.  The call site should emit
    /// `DiagnosticCode::TypeUndetermined` and poison the call.
    UnboundParam {
        /// "list" / "set" / "map"
        kind_name: &'static str,
        /// Human-readable type-parameter display (e.g. `"T"` or `"(K, V)"`).
        display: String,
    },
    /// The arg kind and the param type are incompatible (e.g. `ListLiteral` vs
    /// `Map<K,V>`) — compile with `expected_type = None` (existing default path).
    NoMatch,
}

/// Classify an empty collection-literal argument against its substituted
/// parameter type, returning a [`PushDownResult`].
///
/// `arg_kind` is the AST kind of the empty literal; `param_type_subst` is the
/// selected candidate's parameter type after substituting non-empty-arg bindings.
fn push_down_expected_for_empty_coll(
    arg_kind: &reify_ast::ExprKind,
    param_type_subst: &Type,
) -> PushDownResult {
    match (arg_kind, param_type_subst) {
        (reify_ast::ExprKind::ListLiteral(_), Type::List(elem)) => {
            if type_carries_type_param(elem) {
                PushDownResult::UnboundParam {
                    kind_name: "list",
                    display: format!("{elem}"),
                }
            } else {
                PushDownResult::Concrete(param_type_subst.clone())
            }
        }
        (reify_ast::ExprKind::SetLiteral(_), Type::Set(elem)) => {
            if type_carries_type_param(elem) {
                PushDownResult::UnboundParam {
                    kind_name: "set",
                    display: format!("{elem}"),
                }
            } else {
                PushDownResult::Concrete(param_type_subst.clone())
            }
        }
        (reify_ast::ExprKind::MapLiteral(_), Type::Map(k, v)) => {
            if type_carries_type_param(k) || type_carries_type_param(v) {
                PushDownResult::UnboundParam {
                    kind_name: "map",
                    display: format!("({k}, {v})"),
                }
            } else {
                PushDownResult::Concrete(param_type_subst.clone())
            }
        }
        _ => PushDownResult::NoMatch,
    }
}

// ── end task-4703 δ push-down helpers ────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// The compiler expression-recursion cap fires at
    /// `MAX_COMPILE_RECURSION_DEPTH`: pre-seeding the thread-local with that
    /// many live `RecursionDepthGuard`s (pure counter bumps, no real frames)
    /// makes even a trivial `NumberLiteral` compile to a `Type::Error` poison
    /// carrying the `ExpressionNestingTooDeep` diagnostic — while without the
    /// pre-seed the same expr compiles cleanly. Mirrors the
    /// `trait_requirements.rs` "invoke at MAX+1 directly" test strategy, and
    /// exercises the cap without real deep recursion.
    #[test]
    fn compile_expr_recursion_cap_fires_past_max_depth() {
        use crate::recursion_guard::{MAX_COMPILE_RECURSION_DEPTH, RecursionDepthGuard};

        let trivial = reify_ast::Expr {
            kind: reify_ast::ExprKind::NumberLiteral {
                value: 1.0,
                is_real: false,
            },
            span: reify_core::SourceSpan::new(0, 1),
        };
        let scope = CompilationScope::new("test");
        let enum_defs: Vec<reify_ir::EnumDef> = vec![];
        let functions: Vec<CompiledFunction> = vec![];

        // Baseline: with no pre-seeded depth, the trivial expr compiles cleanly
        // (proves the cap only fires past MAX, not on ordinary input).
        {
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let compiled =
                compile_expr(&trivial, &scope, &enum_defs, &functions, &mut diagnostics);
            assert_ne!(
                compiled.result_type,
                Type::Error,
                "trivial expr should compile without the cap engaged"
            );
            assert!(
                !diagnostics.iter().any(|d| d.code
                    == Some(reify_core::DiagnosticCode::ExpressionNestingTooDeep)),
                "no too-deep diagnostic without pre-seeded depth, got: {:?}",
                diagnostics
            );
        }

        // Cap: pre-seed MAX live guards so the real cegwe entry pushes the depth
        // to MAX+1 and the cap fires — poison result + the too-deep diagnostic.
        let guards: Vec<RecursionDepthGuard> = (0..MAX_COMPILE_RECURSION_DEPTH)
            .map(|_| RecursionDepthGuard::enter())
            .collect();
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let compiled = compile_expr(&trivial, &scope, &enum_defs, &functions, &mut diagnostics);
        assert_eq!(
            compiled.result_type,
            Type::Error,
            "cap should poison the result once depth exceeds MAX"
        );
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == Some(reify_core::DiagnosticCode::ExpressionNestingTooDeep)),
            "expected the ExpressionNestingTooDeep diagnostic, got: {:?}",
            diagnostics
        );

        // Releasing the pre-seeded guards must return the counter to 0 (and
        // re-arm the report latch), so the NEXT compile on this thread is not
        // permanently poisoned. Without this re-run, an early-return path that
        // leaked a count (or dropped the guard eagerly) would go unnoticed.
        drop(guards);
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let compiled = compile_expr(&trivial, &scope, &enum_defs, &functions, &mut diagnostics);
        assert_ne!(
            compiled.result_type,
            Type::Error,
            "a later compile on the same thread must not inherit the cap"
        );
        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code == Some(reify_core::DiagnosticCode::ExpressionNestingTooDeep)),
            "the depth counter must return to 0 once the guards drop, got: {:?}",
            diagnostics
        );
    }

    /// A WIDE node sitting at the cap boundary reports the too-deep error ONCE,
    /// not once per over-deep child (the `recursion_guard` reporting contract —
    /// otherwise a 3-element literal would spam three identical diagnostics into
    /// the GUI error panel). Every child still fails: the list's element type
    /// comes out poisoned.
    #[test]
    fn compile_expr_recursion_cap_reports_once_for_wide_boundary_node() {
        use crate::recursion_guard::{MAX_COMPILE_RECURSION_DEPTH, RecursionDepthGuard};

        let num = || reify_ast::Expr {
            kind: reify_ast::ExprKind::NumberLiteral {
                value: 1.0,
                is_real: false,
            },
            span: reify_core::SourceSpan::new(0, 1),
        };
        // Three children, so pre-latch this node would emit three diagnostics.
        let wide = reify_ast::Expr {
            kind: reify_ast::ExprKind::ListLiteral(vec![num(), num(), num()]),
            span: reify_core::SourceSpan::new(0, 1),
        };
        let scope = CompilationScope::new("test");
        let enum_defs: Vec<reify_ir::EnumDef> = vec![];
        let functions: Vec<CompiledFunction> = vec![];

        // MAX-1 pre-seeded guards: the list literal itself enters at exactly MAX
        // (allowed, so its arm runs and compiles every element), and each child
        // enters at MAX+1 — the cap fires once per child.
        let guards: Vec<RecursionDepthGuard> = (0..MAX_COMPILE_RECURSION_DEPTH - 1)
            .map(|_| RecursionDepthGuard::enter())
            .collect();
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let _ = compile_expr(&wide, &scope, &enum_defs, &functions, &mut diagnostics);
        let too_deep = diagnostics
            .iter()
            .filter(|d| d.code == Some(reify_core::DiagnosticCode::ExpressionNestingTooDeep))
            .count();
        assert_eq!(
            too_deep, 1,
            "a wide over-deep node must report once, not once per child: {:?}",
            diagnostics
        );
        drop(guards);
    }

    /// Verify the `unwrap_or_else` safety fallback in `resolve_collection_sub_to_list`:
    /// when `sub_component_types` has no entry for the sub name (as in a manually-constructed
    /// CompilationScope used in unit tests), the field name is used as the StructureRef name.
    ///
    /// This path cannot be triggered by the full compilation pipeline (entity.rs always
    /// populates `sub_component_types` for every sub declaration), but it must not panic —
    /// and this test documents and guards that contract.
    #[test]
    fn collection_sub_fallback_missing_sub_component_types_uses_field_name() {
        let mut scope = CompilationScope::new("S");
        // Populate collection_sub_names so the name is recognised as a collection sub,
        // but leave sub_component_types and sub_member_types empty.
        scope.collection_sub_names.insert("parts".to_string());

        let result = resolve_collection_sub_to_list(&scope, "parts");

        // Cell ID should be S.__list_parts
        let expected_id = ValueCellId::new("S", "__list_parts");
        let refs = result.collect_value_refs();
        assert!(
            refs.contains(&expected_id),
            "safety-fallback cell ID should be S.__list_parts, got: {:?}",
            refs
        );

        // Type should be List(StructureRef("parts")) — the field name, not a structure type name
        match &result.result_type {
            Type::List(inner) => {
                assert_eq!(
                    inner.as_ref(),
                    &Type::StructureRef("parts".to_string()),
                    "safety-fallback inner type should be StructureRef(\"parts\") (field name), got: {:?}",
                    inner
                );
            }
            other => panic!("expected List type, got: {:?}", other),
        }
    }

    /// `make_poison_literal` pushes the supplied `Diagnostic` into the vec and
    /// returns `CompiledExpr::literal(Value::Undef, Type::Error)`.
    ///
    /// Verifies the new by-construction invariant: the helper is responsible for
    /// the push, so callers no longer need the `let n = diagnostics.len()` /
    /// `diagnostics.push(...)` / `make_poison_literal(diagnostics, n)` pattern.
    #[test]
    fn make_poison_literal_pushes_error_diagnostic_and_returns_poison_literal() {
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let result = make_poison_literal(
            &mut diagnostics,
            Diagnostic::error("root cause")
                .with_label(DiagnosticLabel::new(SourceSpan::prelude(), "here")),
        );
        // Diagnostic was pushed internally.
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].severity, Severity::Error);
        assert_eq!(diagnostics[0].message, "root cause");
        // Returned expr is the poison literal.
        assert_eq!(result.result_type, Type::Error);
        assert!(
            matches!(result.kind, CompiledExprKind::Literal(_)),
            "expected Literal kind, got: {:?}",
            result.kind
        );
    }

    /// `make_poison_literal` fires the `debug_assert!` when given a diagnostic
    /// whose severity is not `Severity::Error`.
    ///
    /// The new API enforces the "push paired with poison" invariant by
    /// construction: the helper itself pushes, so the only check left is that
    /// callers don't accidentally pass a Warning or Info diagnostic.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "severity")]
    fn make_poison_literal_panics_with_non_error_severity_diagnostic() {
        make_poison_literal(&mut vec![], Diagnostic::warning("not an error"));
    }

    /// `make_poison_type` pushes the supplied `Diagnostic` into the vec and
    /// returns `Type::Error`.
    ///
    /// Mirrors `make_poison_literal_pushes_error_diagnostic_and_returns_poison_literal`
    /// for the parallel `make_poison_type` helper so both helpers have explicit
    /// positive-behavior coverage.
    #[test]
    fn make_poison_type_pushes_error_diagnostic_and_returns_type_error() {
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let result = make_poison_type(
            &mut diagnostics,
            Diagnostic::error("ICE: no bounds")
                .with_label(DiagnosticLabel::new(SourceSpan::prelude(), "here")),
        );
        // Diagnostic was pushed internally.
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].severity, Severity::Error);
        assert_eq!(diagnostics[0].message, "ICE: no bounds");
        // Returned type is the poison sentinel.
        assert_eq!(result, Type::Error);
    }

    /// `make_poison_type` fires the `debug_assert!` when given a diagnostic
    /// whose severity is not `Severity::Error`.
    ///
    /// Mirrors `make_poison_literal_panics_with_non_error_severity_diagnostic`
    /// for the Type helper so both helpers have explicit panic-contract coverage.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "severity")]
    fn make_poison_type_panics_with_non_error_severity_diagnostic() {
        let _ = make_poison_type(&mut vec![], Diagnostic::info("wrong severity"));
    }

    /// `try_emit_cross_sub_geometry` must name the child **structure type** in the
    /// diagnostic's "compose geometry inside '...'" phrase, not the sub instance name.
    ///
    /// Concretely: given `sub bolts : List<Bolt>`, the diagnostic for the still-
    /// unsupported collection-sub geometry access must say "compose geometry
    /// inside 'Bolt'" — not "inside 'bolts'".  The distinction is the
    /// `sub_realization_names ⊂ sub_component_types` invariant (task-3420):
    /// `sub_component_types` maps the instance name ("bolts") to the structure type
    /// name ("Bolt"), and the lookup in `try_emit_cross_sub_geometry` uses that
    /// mapping.  If the mapping were absent the fallback would silently produce
    /// "inside 'bolts'" (lower-case instance name), which is the bug this invariant
    /// exists to prevent.
    ///
    /// This is an end-to-end test using the full compile pipeline so it exercises
    /// the production code path through `entity.rs` (which populates both maps) and
    /// through `try_emit_cross_sub_geometry` (which consumes them).
    ///
    /// **Task 3441 note.**  The original test used `sub inner = Inner()` +
    /// `let copy = self.inner.body` to exercise the diagnostic path.  Task 3441
    /// flipped non-collection sub geometry access to a working-path lowering, so
    /// the diagnostic no longer fires for that shape.  The test now uses a
    /// **collection sub** (`bolts : List<Bolt>` with `bolts[0].body`) to keep
    /// exercising the same diagnostic-emitting branch — collection-sub cross-sub
    /// geometry remains deferred in v0.1 and continues to call
    /// `try_emit_cross_sub_geometry`.
    #[test]
    fn cross_sub_geometry_diagnostic_names_child_structure_type() {
        use reify_test_support::compile_source;
        use reify_core::Severity;
        // "Bolt" (capital-B structure type) vs "bolts" (lower-case instance name).
        // The diagnostic's "compose geometry inside '...'" phrase must use the former.
        let source = r#"pub structure Bolt {
    param body : Solid = cylinder(2mm, 10mm)
}
pub structure Rack {
    sub bolts : List<Bolt>
    let first = bolts[0].body
}"#;
        let compiled = compile_source(source);
        let errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();

        // (a) A geometry-specific diagnostic must fire.
        let geometry_diagnostic = errors
            .iter()
            .find(|d| d.message.contains("geometry") && d.message.contains("not yet"));
        assert!(
            geometry_diagnostic.is_some(),
            "expected a geometry-specific diagnostic for `bolts[0].body`; got: {:?}",
            errors.iter().map(|d| &d.message).collect::<Vec<_>>()
        );

        // (b) The "compose geometry inside '...'" phrase must name 'Bolt' (capital-B
        //     structure type name from sub_component_types), not 'bolts' (instance name).
        //     This directly pins the behavior the sub_realization_names ⊂ sub_component_types
        //     invariant exists to preserve.
        let msg = &geometry_diagnostic.unwrap().message;
        assert!(
            msg.contains("inside 'Bolt'"),
            "diagnostic must say \"inside 'Bolt'\" (the structure type name), \
             not \"inside 'bolts'\" (the instance name); got: {:?}",
            msg
        );
    }

    /// `try_emit_cross_sub_geometry` must panic (not silently fall back) when
    /// `sub_realization_names` contains an entry for a sub but `sub_component_types`
    /// does not — in **all** build modes (debug and release).
    ///
    /// ## What this test pins
    ///
    /// The `sub_component_types.get(sub_name)` lookup enforces the
    /// `sub_realization_names ⊂ sub_component_types` invariant in both debug and
    /// release builds (task-3431), unlike the previous `debug_assert!` +
    /// `.unwrap_or(sub_name)` combination which only caught violations in debug
    /// builds and silently mis-named the child structure in release.  The panic
    /// message dynamically names the offending sub instance (task-3439), so
    /// `expected = "'inner'"` proves both that the correct enforcement site fired
    /// **and** that the runtime sub name reached the panic message.
    ///
    /// ## Why this test is NOT `#[cfg(debug_assertions)]`-gated
    ///
    /// The explicit goal of task-3431 is to make the enforcement active in **release**
    /// builds too. Gating the test on `debug_assertions` would only verify debug-only
    /// behavior — exactly the gap this task closes. Omitting the gate ensures the
    /// `#[should_panic]` assertion is checked in both profiles.
    ///
    /// ## Why this test calls `try_emit_cross_sub_geometry` directly
    ///
    /// The invariant-violating state (a sub in `sub_realization_names` with no
    /// corresponding entry in `sub_component_types`) is unreachable via the public
    /// compile API — `entity.rs` always populates both maps together. The helper
    /// must be called directly to reach the panicking code path.
    ///
    /// ## Why `expected = "'inner'"` rather than a static tag
    ///
    /// `'inner'` can only appear in the panic message when the runtime `sub_name`
    /// value is interpolated — the format literal contains no instance name.  This
    /// pins both release-enforcement and dynamic naming (task-3439) in one assertion,
    /// without coupling to the surrounding prose of the message.
    #[test]
    #[should_panic(expected = "'inner'")]
    fn try_emit_cross_sub_geometry_panics_on_invariant_violation_in_all_builds() {
        use std::collections::BTreeSet;
        let mut scope = CompilationScope::new("Outer");
        // Populate sub_realization_names["inner"] = {"body"} but deliberately leave
        // sub_component_types empty — this violates the invariant and must panic.
        scope
            .sub_realization_names
            .insert("inner".to_string(), BTreeSet::from(["body".to_string()]));
        // sub_component_types intentionally not populated.
        try_emit_cross_sub_geometry(
            &scope,
            "inner",
            "body",
            reify_core::SourceSpan::prelude(),
            &mut Vec::new(),
        );
    }

    /// `resolve_cluster_inner_member` must NOT panic when called with an empty
    /// `per_arm` slice (review-cycle-1 robustness fix; task 2373 step-21/22).
    ///
    /// Before the fix, the helper computed `missing` = empty (vacuously true on
    /// empty input), entered the all-arms-have-the-field branch, then indexed
    /// `lookups[0]` → index-out-of-bounds panic.
    ///
    /// Contract: an empty `per_arm` is treated as "cluster has no resolvable arm
    /// structures" and emits the same diagnostic shape as the inner-call-site
    /// fallback at expr.rs:1049-1059, then returns a poison literal so downstream
    /// expressions don't cascade. Both `sub_qualifier = None` and
    /// `sub_qualifier = Some(...)` paths are covered: the latter pins the
    /// `"sub '<name>'"` qualifier substring expected by external-scope callers.
    #[test]
    fn resolve_cluster_inner_member_empty_per_arm_returns_poison_without_panic() {
        // Case 1: sub_qualifier = None (inner self.<cluster>.<inner> call site).
        let per_arm: Vec<(String, std::collections::BTreeMap<String, Type>)> = vec![];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let result = resolve_cluster_inner_member(
            &per_arm,
            "anything",
            "Bolt",
            "head",
            None,
            SourceSpan::prelude(),
            &mut diagnostics,
        );
        // (b) returned CompiledExpr.result_type == Type::Error.
        assert_eq!(
            result.result_type,
            Type::Error,
            "empty per_arm must return a poison literal (Type::Error), got: {:?}",
            result.result_type
        );
        // (c) exactly one Severity::Error diagnostic mentioning the cluster shape.
        assert_eq!(
            diagnostics.len(),
            1,
            "empty per_arm must push exactly one diagnostic, got {} diagnostics: {:?}",
            diagnostics.len(),
            diagnostics
        );
        assert_eq!(diagnostics[0].severity, Severity::Error);
        assert!(
            diagnostics[0].message.contains("match-arm cluster"),
            "diagnostic must mention 'match-arm cluster' for cluster shape; got: {:?}",
            diagnostics[0].message
        );
        assert!(
            diagnostics[0].message.contains("head"),
            "diagnostic must name the empty cluster ('head'); got: {:?}",
            diagnostics[0].message
        );

        // Case 2: sub_qualifier = Some("bolt") (external <sub>.<cluster>.<inner>
        // call site). Diagnostic must contain the qualifier fragment.
        let mut diagnostics2: Vec<Diagnostic> = vec![];
        let result2 = resolve_cluster_inner_member(
            &per_arm,
            "anything",
            "Driver.bolt",
            "head",
            Some("bolt"),
            SourceSpan::prelude(),
            &mut diagnostics2,
        );
        assert_eq!(
            result2.result_type,
            Type::Error,
            "empty per_arm with sub qualifier must also return Type::Error"
        );
        assert_eq!(diagnostics2.len(), 1);
        assert_eq!(diagnostics2[0].severity, Severity::Error);
        assert!(
            diagnostics2[0].message.contains("sub 'bolt'"),
            "external-call-site diagnostic must include qualifier `sub 'bolt'`; got: {:?}",
            diagnostics2[0].message
        );
    }

    /// Builds the shared per-arm fixture for the missing-arm unit tests:
    /// `HexHead` has `head_thickness : Real`; `SocketHead` is missing it.
    /// Reuses the canonical Hex/Socket arm-name pairing from the integration
    /// tests (`match_arm_decl_group_typing_tests.rs`) so both test layers share
    /// the same conceptual fixture.
    fn missing_arm_fixture() -> Vec<(String, std::collections::BTreeMap<String, Type>)> {
        vec![
            (
                "HexHead".to_string(),
                [("head_thickness".to_string(), Type::dimensionless_scalar())]
                    .into_iter()
                    .collect(),
            ),
            // SocketHead is missing "head_thickness" → it is the missing arm.
            ("SocketHead".to_string(), std::collections::BTreeMap::new()),
        ]
    }

    /// Covers the missing-arm branch of `resolve_cluster_inner_member` with
    /// `sub_qualifier = None` (self.<cluster>.<inner> call site).  Pins the
    /// poison-literal return to lock in the anti-cascade contract at the helper
    /// boundary: when one or more match-arm types lack the requested field the
    /// helper must name those arms in the diagnostic and return `Type::Error` so
    /// downstream expressions do not attempt to dereference an absent cell.
    #[test]
    fn resolve_cluster_inner_member_missing_arm_unqualified_diagnostic() {
        let per_arm = missing_arm_fixture();
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let result = resolve_cluster_inner_member(
            &per_arm,
            "head_thickness",
            "Bolt",
            "head",
            None,
            SourceSpan::prelude(),
            &mut diagnostics,
        );
        assert_eq!(
            result.result_type,
            Type::Error,
            "missing-arm path must return a poison literal (Type::Error); got: {:?}",
            result.result_type
        );
        assert_eq!(
            diagnostics.len(),
            1,
            "missing-arm path must emit exactly one diagnostic; got {} diagnostics: {:?}",
            diagnostics.len(),
            diagnostics
        );
        assert_eq!(diagnostics[0].severity, Severity::Error);
        assert!(
            diagnostics[0].message.contains("SocketHead"),
            "diagnostic must name the missing arm 'SocketHead'; got: {:?}",
            diagnostics[0].message
        );
        assert!(
            !diagnostics[0].message.contains("sub '"),
            "unqualified call must not include 'sub \\'' qualifier preamble; got: {:?}",
            diagnostics[0].message
        );
    }

    /// Covers the missing-arm branch of `resolve_cluster_inner_member` with
    /// `sub_qualifier = Some("bolt")` (external <sub>.<cluster>.<inner> call site).
    /// Companion to `resolve_cluster_inner_member_missing_arm_unqualified_diagnostic`
    /// (unqualified case); the two tests together lock in both qualifier branches of
    /// the format string at expr.rs:200-203 and 244-248 independently so a regression
    /// in the qualifier-preamble path shows up as a distinct failure.
    #[test]
    fn resolve_cluster_inner_member_missing_arm_qualified_diagnostic() {
        let per_arm = missing_arm_fixture();
        let mut diagnostics: Vec<Diagnostic> = vec![];
        // scoped_entity uses the external-call shape "Driver.bolt" to mirror the
        // empty-per_arm sibling test's external-case fixture at expr.rs:2618.
        let result = resolve_cluster_inner_member(
            &per_arm,
            "head_thickness",
            "Driver.bolt",
            "head",
            Some("bolt"),
            SourceSpan::prelude(),
            &mut diagnostics,
        );
        assert_eq!(
            result.result_type,
            Type::Error,
            "missing-arm path with qualifier must return Type::Error; got: {:?}",
            result.result_type
        );
        assert_eq!(
            diagnostics.len(),
            1,
            "missing-arm path must emit exactly one diagnostic; got {} diagnostics: {:?}",
            diagnostics.len(),
            diagnostics
        );
        assert_eq!(diagnostics[0].severity, Severity::Error);
        assert!(
            diagnostics[0].message.contains("SocketHead"),
            "diagnostic must name the missing arm 'SocketHead'; got: {:?}",
            diagnostics[0].message
        );
        assert!(
            diagnostics[0].message.contains("sub 'bolt'"),
            "qualified diagnostic must contain \"sub 'bolt'\"; got: {:?}",
            diagnostics[0].message
        );
    }

    /// `compile_expr_guarded` on `self.<cluster>.<inner>` must use the helper's
    /// empty-per_arm diagnostic when the cluster is registered but
    /// `match_arm_group_arm_member_types` has no entry for it (producer-side bug).
    ///
    /// This path is unreachable through the full compilation pipeline (entity.rs's
    /// `if !group_arms.is_empty()` gate prevents `register_match_arm_group` from
    /// being called when no arms compile), so the test hand-constructs a
    /// `CompilationScope` to exercise the call-site branch directly.
    ///
    /// Paired coverage at both call-site and helper levels
    /// (`resolve_cluster_inner_member_empty_per_arm_returns_poison_without_panic`)
    /// prevents future drift from reintroducing the duplication removed in task 2869.
    #[test]
    fn compile_expr_inner_cluster_missing_per_arm_returns_helper_diagnostic() {
        use reify_ir::Value;

        // Build the scope: entity "Bolt" with a registered "head" cluster but no
        // per-arm type map — this is the bug-condition the test pins.
        let mut scope = CompilationScope::new("Bolt");
        scope.is_entity_scope = true;
        let group = GuardedDeclGroup {
            name: "head".to_string(),
            arms: vec![GuardedDeclArm {
                guard_expr: CompiledExpr::literal(Value::Bool(true), Type::Bool),
                guard_value_cell: ValueCellId::new("Bolt", "__guard_0"),
                arm_type: Type::StructureRef("HexHead".to_string()),
            }],
        };
        scope.register_match_arm_group("head", group);
        // Deliberately leave `match_arm_group_arm_member_types` empty for "head".

        // Build AST: self.head.across_flats (two nested MemberAccess nodes).
        let self_expr = reify_ast::Expr {
            kind: reify_ast::ExprKind::Ident("self".to_string()),
            span: SourceSpan::prelude(),
        };
        let self_head = reify_ast::Expr {
            kind: reify_ast::ExprKind::MemberAccess {
                object: Box::new(self_expr),
                member: "head".to_string(),
            },
            span: SourceSpan::prelude(),
        };
        let expr = reify_ast::Expr {
            kind: reify_ast::ExprKind::MemberAccess {
                object: Box::new(self_head),
                member: "across_flats".to_string(),
            },
            span: SourceSpan::prelude(),
        };

        let mut diagnostics: Vec<Diagnostic> = vec![];
        let mut lambda_counter = 0u32;
        let result = compile_expr_guarded(
            &expr,
            &scope,
            &[],
            &[],
            &mut diagnostics,
            None,
            &mut lambda_counter,
        );

        // (a) poison literal returned.
        assert_eq!(
            result.result_type,
            Type::Error,
            "missing per_arm at inner call site must return Type::Error; got: {:?}",
            result.result_type
        );
        // (b) exactly one Severity::Error diagnostic.
        assert_eq!(
            diagnostics.len(),
            1,
            "missing per_arm must produce exactly one diagnostic; got {}: {:?}",
            diagnostics.len(),
            diagnostics
        );
        assert_eq!(diagnostics[0].severity, Severity::Error);
        // (c) message matches the helper's empty-per_arm shape.
        assert!(
            diagnostics[0]
                .message
                .contains("match-arm cluster 'head' has no resolvable arm structures"),
            "diagnostic must mention the cluster shape; got: {:?}",
            diagnostics[0].message
        );
        assert!(
            diagnostics[0]
                .message
                .contains("cannot resolve member 'across_flats'"),
            "diagnostic must name the unresolvable member; got: {:?}",
            diagnostics[0].message
        );
        // (d) label text mirrors the helper's empty-per_arm label.
        let label_msgs: Vec<&str> = diagnostics[0]
            .labels
            .iter()
            .map(|l| l.message.as_str())
            .collect();
        assert!(
            label_msgs.contains(&"cluster has no resolved arm structures"),
            "diagnostic must carry the cluster label; got labels: {:?}",
            label_msgs
        );
    }

    /// `try_resolve_cross_sub_geometry_value_ref` must emit
    /// `CompiledExprKind::CrossSubGeometryRef` (the typed discriminator added in
    /// task-3508), NOT `CompiledExprKind::ValueRef`.
    ///
    /// Before task-3508 the producer called `CompiledExpr::value_ref`, so the
    /// bare-let drop site in entity.rs had to use the fragile
    /// `entity.contains('.')` heuristic. After task-3508 the producer calls
    /// `CompiledExpr::cross_sub_geometry_ref`, making the consumer's
    /// pattern match structurally unambiguous.
    ///
    /// RED until step-4 flips the producer from `value_ref` to
    /// `cross_sub_geometry_ref`.
    #[test]
    fn try_resolve_cross_sub_geometry_value_ref_emits_typed_discriminator() {
        use std::collections::{BTreeMap, BTreeSet};
        use reify_core::Type;
        use reify_ir::CompiledExprKind;

        let mut scope = CompilationScope::new("Outer");
        scope
            .sub_component_types
            .insert("inner".to_string(), "Inner".to_string());
        // Empty inner member-type map so the realization-name branch governs.
        scope
            .sub_member_types
            .insert("inner".to_string(), BTreeMap::new());
        scope
            .sub_realization_names
            .insert("inner".to_string(), BTreeSet::from(["body".to_string()]));

        // (a) helper must return Some.
        let result = try_resolve_cross_sub_geometry_value_ref(&scope, "inner", "body");
        assert!(result.is_some(), "expected Some from the helper for a known realization");

        let result = result.unwrap();

        // (b) kind must be CrossSubGeometryRef (not ValueRef) — the typed discriminator.
        assert!(
            matches!(result.kind, CompiledExprKind::CrossSubGeometryRef(_)),
            "producer must emit CrossSubGeometryRef, not ValueRef, after task 3508 (got {:?})",
            result.kind
        );
        // (c) kind must NOT be ValueRef.
        assert!(
            !matches!(result.kind, CompiledExprKind::ValueRef(_)),
            "producer must not emit ValueRef after task 3508"
        );
        // (d) inner ValueCellId must carry the scoped entity stamp and member name.
        if let CompiledExprKind::CrossSubGeometryRef(vid) = &result.kind {
            assert_eq!(vid.entity, "Outer.inner");
            assert_eq!(vid.member, "body");
        }
        // (e) result_type must be Type::Geometry.
        assert_eq!(result.result_type, Type::Geometry);
    }

    // ───────────────────────────────────────────────────────────────────────
    // task 3540 step-15: structure-instance ctor lowering (RED)
    //
    // When a FunctionCall callee resolves to a `structure def` template in
    // `scope.template_registry`, the compiler must emit
    // `CompiledExprKind::StructureInstanceCtor` instead of a stdlib
    // `FunctionCall` (design-decision-2). type_id is a baked
    // `StructureTypeId(0)` placeholder; (type_name, version) are authoritative
    // (esc-3540-173 / RULING 2+3). version is read via `template.version()`
    // (the @version(N) accessor, esc-3540-176). Builtins (e.g. `cos`) are NOT
    // perturbed.
    //
    // NOTE (escalate_info, design_concern, non-blocking): plan step-15(b)
    // posits a `Beam { length: 2.0m }` "named-arg form". There is no
    // record/struct-literal `ExprKind` in the surface grammar
    // (reify-syntax/src/lib.rs ExprKind has FunctionCall only) — structure
    // construction is positional-call form exclusively. Scenario (b) is
    // therefore covered by the positional-binding test below rather than a
    // separate `{}` form.
    // ───────────────────────────────────────────────────────────────────────

    /// Build a minimal structure-def `TopologyTemplate` with the given
    /// `(param_name, default)` params (mirrors scc.rs::minimal_template).
    fn sct_template(
        name: &str,
        params: &[(&str, Option<CompiledExpr>)],
    ) -> crate::types::TopologyTemplate {
        let value_cells = params
            .iter()
            .map(|(pname, default)| crate::types::ValueCellDecl {
                id: ValueCellId::new(name, *pname),
                kind: crate::types::ValueCellKind::Param,
                visibility: crate::types::Visibility::Public,
                is_aux: false,
                cell_type: Type::dimensionless_scalar(),
                default_expr: default.clone(),
                solver_hints: vec![],
                span: SourceSpan::prelude(),
            })
            .collect();
        crate::types::TopologyTemplate {
            name: name.to_string(),
            doc: None,
            entity_kind: crate::types::EntityKind::Structure,
            visibility: crate::types::Visibility::Public,
            type_params: vec![],
            trait_bounds: vec![],
            value_cells,
            constraints: vec![],
            realizations: vec![],
            sub_components: vec![],
            relations: vec![],
            ports: vec![],
            connections: vec![],
            guarded_groups: vec![],
            structure_controlling: std::collections::HashSet::new(),
            objective: None,
            meta: std::collections::HashMap::new(),
            content_hash: ContentHash(0),
            is_recursive: false,
            annotations: vec![],
            pragmas: vec![],
            match_arm_groups: vec![],
            forall_templates: vec![],
            assoc_fns: vec![],
            assoc_types: vec![],
        }
    }

    fn call_expr(name: &str, args: Vec<reify_ast::Expr>) -> reify_ast::Expr {
        let n = args.len();
        reify_ast::Expr {
            kind: reify_ast::ExprKind::FunctionCall {
                name: name.to_string(),
                args,
                arg_names: vec![None; n],
            },
            span: SourceSpan::prelude(),
        }
    }

    fn num_expr(v: f64) -> reify_ast::Expr {
        reify_ast::Expr {
            kind: reify_ast::ExprKind::NumberLiteral {
                value: v,
                is_real: true,
            },
            span: SourceSpan::prelude(),
        }
    }

    /// Like `call_expr`, but carries a caller-supplied (non-prelude) span —
    /// task 4089 step-3: drives the StructureInstanceCtor span-threading test.
    fn call_expr_at(name: &str, args: Vec<reify_ast::Expr>, span: SourceSpan) -> reify_ast::Expr {
        let n = args.len();
        reify_ast::Expr {
            kind: reify_ast::ExprKind::FunctionCall {
                name: name.to_string(),
                args,
                arg_names: vec![None; n],
            },
            span,
        }
    }

    #[test]
    fn structure_def_zero_arg_call_lowers_to_ctor() {
        let tmpl = sct_template(
            "Steel_AISI_1045",
            &[(
                "youngs_modulus",
                Some(CompiledExpr::literal(Value::Int(200), Type::Int)),
            )],
        );
        let mut registry: std::collections::HashMap<String, &crate::types::TopologyTemplate> =
            std::collections::HashMap::new();
        registry.insert("Steel_AISI_1045".to_string(), &tmpl);

        let mut scope = CompilationScope::new("Host");
        scope.is_entity_scope = true;
        scope.set_template_registry(&registry);

        let mut diags: Vec<Diagnostic> = vec![];
        let result = compile_expr(
            &call_expr("Steel_AISI_1045", vec![]),
            &scope,
            &[],
            &[],
            &mut diags,
        );

        match &result.kind {
            CompiledExprKind::StructureInstanceCtor {
                type_name,
                version,
                ordered_args,
                defaults,
                ..
            } => {
                assert_eq!(type_name, "Steel_AISI_1045");
                assert_eq!(*version, 1, "absent @version defaults to 1 via version()");
                assert!(ordered_args.is_empty(), "zero-arg call → no ordered args");
                assert!(
                    defaults.iter().any(|(n, _)| n == "youngs_modulus"),
                    "omitted param's default must be captured, got {:?}",
                    defaults.iter().map(|(n, _)| n).collect::<Vec<_>>()
                );
            }
            other => panic!("expected StructureInstanceCtor, got {:?}", other),
        }
        assert_eq!(
            result.result_type,
            Type::StructureRef("Steel_AISI_1045".to_string())
        );
    }

    #[test]
    fn structure_def_positional_args_bind_in_declaration_order() {
        let tmpl = sct_template(
            "PointLoad",
            &[
                ("target", Some(CompiledExpr::literal(Value::Undef, Type::dimensionless_scalar()))),
                (
                    "magnitude",
                    Some(CompiledExpr::literal(Value::Int(0), Type::Int)),
                ),
            ],
        );
        let mut registry: std::collections::HashMap<String, &crate::types::TopologyTemplate> =
            std::collections::HashMap::new();
        registry.insert("PointLoad".to_string(), &tmpl);

        let mut scope = CompilationScope::new("Host");
        scope.is_entity_scope = true;
        scope.set_template_registry(&registry);

        let mut diags: Vec<Diagnostic> = vec![];
        let result = compile_expr(
            &call_expr("PointLoad", vec![num_expr(5.0)]),
            &scope,
            &[],
            &[],
            &mut diags,
        );

        match &result.kind {
            CompiledExprKind::StructureInstanceCtor {
                ordered_args,
                defaults,
                ..
            } => {
                assert_eq!(ordered_args.len(), 1, "one positional arg supplied");
                assert_eq!(
                    ordered_args[0].0, "target",
                    "first positional binds to first param in declaration order"
                );
                assert!(
                    defaults.iter().any(|(n, _)| n == "magnitude"),
                    "uncovered param keeps its default"
                );
                assert!(
                    !defaults.iter().any(|(n, _)| n == "target"),
                    "covered param must NOT appear in defaults"
                );
            }
            other => panic!("expected StructureInstanceCtor, got {:?}", other),
        }
    }

    // ── task 4089 step-3 RED: StructureInstanceCtor.span threading ──────────
    //
    // Compiling a structure-def ctor call must populate the NEW `span` field
    // with the AST `FunctionCall` node's own source span (the same span the
    // ctor arm already uses for diagnostics, e.g. `expr.span` at the
    // deprecation-warning call a few lines above the ctor-emission `return`).
    // Fails until step-4 adds the `span` field/param.
    #[test]
    fn structure_def_ctor_call_carries_source_span() {
        let tmpl = sct_template(
            "FixedSupport",
            &[(
                "target",
                Some(CompiledExpr::literal(Value::Undef, Type::dimensionless_scalar())),
            )],
        );
        let mut registry: std::collections::HashMap<String, &crate::types::TopologyTemplate> =
            std::collections::HashMap::new();
        registry.insert("FixedSupport".to_string(), &tmpl);

        let mut scope = CompilationScope::new("Host");
        scope.is_entity_scope = true;
        scope.set_template_registry(&registry);

        let mut diags: Vec<Diagnostic> = vec![];
        let call_span = SourceSpan::new(40, 68);
        let result = compile_expr(
            &call_expr_at("FixedSupport", vec![], call_span),
            &scope,
            &[],
            &[],
            &mut diags,
        );

        match &result.kind {
            CompiledExprKind::StructureInstanceCtor { span, .. } => {
                assert_eq!(
                    *span,
                    Some(call_span),
                    "StructureInstanceCtor.span must carry the AST ctor call's source span"
                );
            }
            other => panic!("expected StructureInstanceCtor, got {:?}", other),
        }
    }

    #[test]
    fn builtin_call_not_perturbed_by_ctor_path() {
        // Empty template registry → `cos` is not a structure-def → must stay
        // a FunctionCall (the stdlib path), NOT a StructureInstanceCtor.
        let registry: std::collections::HashMap<String, &crate::types::TopologyTemplate> =
            std::collections::HashMap::new();
        let mut scope = CompilationScope::new("Host");
        scope.is_entity_scope = true;
        scope.set_template_registry(&registry);

        let mut diags: Vec<Diagnostic> = vec![];
        let result = compile_expr(
            &call_expr("cos", vec![num_expr(0.0)]),
            &scope,
            &[],
            &[],
            &mut diags,
        );

        assert!(
            !matches!(result.kind, CompiledExprKind::StructureInstanceCtor { .. }),
            "builtin `cos` must not lower to StructureInstanceCtor"
        );
        assert!(
            matches!(result.kind, CompiledExprKind::FunctionCall { .. }),
            "builtin `cos` must remain a FunctionCall, got {:?}",
            result.kind
        );
    }

    /// RBD-β (task 3829, step-9). `body_mass_props` is a **name-recognised
    /// compiler builtin** (registered in `units.rs` `DYNAMICS_QUERY_NAMES`),
    /// NOT a `pub fn`. With an empty template + function registry it must lower
    /// to a stdlib `FunctionCall` whose `result_type` is
    /// `StructureRef("MassProperties")` — set up-front by the `is_dynamics_query`
    /// arm in the `NoUserFunctions` ladder so the cell typechecks (avoiding the
    /// first-arg fallback type, which would be the body's `Solid`/`Real` type
    /// and trip `assert_value_cell_types_representable`). Mirrors
    /// `builtin_call_not_perturbed_by_ctor_path` ("builtin `cos` must remain a
    /// FunctionCall") and the `is_geometry_query_helper => Type::Bool` arm.
    ///
    /// Also pins that a **1-arg call stays 1-arg**: because no user fn declares
    /// an optional `density` default for this name, the `NoUserFunctions` path
    /// performs NO default-padding (the `NoMatch` `try_default_padding` branch
    /// is only reached when same-named user fns exist). This is the load-bearing
    /// reason the builtin approach — rather than a `pub fn` with an optional
    /// `density` default — keeps the "no explicit density" rung (and thus the
    /// `E_DynamicsNoDensity` error path) reachable.
    #[test]
    fn body_mass_props_resolves_to_function_call_returning_mass_properties() {
        // Empty template registry → `body_mass_props` is not a structure-def →
        // it must stay a stdlib FunctionCall, NOT a StructureInstanceCtor.
        let registry: std::collections::HashMap<String, &crate::types::TopologyTemplate> =
            std::collections::HashMap::new();
        let mut scope = CompilationScope::new("Host");
        scope.is_entity_scope = true;
        scope.set_template_registry(&registry);

        // No user functions (`functions = &[]`), so resolution lands in the
        // `NoUserFunctions` arm — the only place the dynamics-query builtin is
        // recognised.
        let mut diags: Vec<Diagnostic> = vec![];
        let result = compile_expr(
            &call_expr("body_mass_props", vec![num_expr(0.0)]),
            &scope,
            &[],
            &[],
            &mut diags,
        );

        match &result.kind {
            CompiledExprKind::FunctionCall { function, args } => {
                assert_eq!(
                    function.name, "body_mass_props",
                    "body_mass_props must lower to a FunctionCall named body_mass_props"
                );
                assert_eq!(
                    args.len(),
                    1,
                    "a 1-arg body_mass_props call must stay 1-arg — it is a NoUserFunctions \
                     builtin, so the NoMatch default-padding branch (which would otherwise pad \
                     an optional `density`) is never reached; got {} args",
                    args.len()
                );
            }
            other => panic!(
                "body_mass_props must lower to a stdlib FunctionCall, got {:?}",
                other
            ),
        }
        assert_eq!(
            result.result_type,
            Type::StructureRef("MassProperties".to_string()),
            "body_mass_props result_type must be StructureRef(MassProperties), set up-front \
             by the is_dynamics_query arm in the NoUserFunctions ladder (not the first-arg \
             fallback); got {:?}",
            result.result_type
        );
    }

    /// End-to-end cell-type test for the §13 joint-constructor family (mechanism
    /// β, task 4311). With an empty template registry (so the lowercase builtins
    /// are NOT structure-def ctors) and empty user functions (so resolution lands
    /// in `NoUserFunctions`), each joint-constructor call must lower to a
    /// `CompiledExprKind::FunctionCall` whose `result_type` is the nominal
    /// `Type::StructureRef(...)` — NOT the first-arg fallback (e.g. Real).
    ///
    /// Tests four names for cross-arm coverage:
    /// - `prismatic` (driving kind) → StructureRef("Prismatic")
    /// - `couple` (coupling kind) → StructureRef("Coupling")
    /// - `bind` (JointBinding) → StructureRef("JointBinding")
    /// - `joint_jacobian` (Jacobian column) → StructureRef("JacobianColumn")
    ///
    /// Mirrors `body_mass_props_resolves_to_function_call_returning_mass_properties`.
    /// RED until step-6 wires the `is_joint_typed_fn` arm into the ladder.
    #[test]
    fn joint_ctor_calls_resolve_to_function_calls_returning_nominal_struct_types() {
        // Empty template registry → joint names are not structure-defs → FunctionCall.
        let registry: std::collections::HashMap<String, &crate::types::TopologyTemplate> =
            std::collections::HashMap::new();
        let mut scope = CompilationScope::new("Host");
        scope.is_entity_scope = true;
        scope.set_template_registry(&registry);

        // Helper: compile a call and assert the result type.
        let check = |name: &str, n_args: usize, expected_type: Type| {
            let args: Vec<reify_ast::Expr> = (0..n_args).map(|_| num_expr(1.0)).collect();
            let mut diags: Vec<Diagnostic> = vec![];
            let result = compile_expr(&call_expr(name, args), &scope, &[], &[], &mut diags);
            match &result.kind {
                CompiledExprKind::FunctionCall { function, .. } => {
                    assert_eq!(
                        function.name, name,
                        "{name} must lower to a FunctionCall named {name}"
                    );
                }
                other => panic!("{name} must lower to a stdlib FunctionCall, got {other:?}"),
            }
            assert_eq!(
                result.result_type,
                expected_type,
                "{name} result_type must be {expected_type:?} (joint β arm), got {:?}",
                result.result_type
            );
        };

        // Driving kind → named kind type.
        check("prismatic", 1, Type::StructureRef("Prismatic".to_string()));
        // Coupling kind → Applied("Coupling", [arg.result_type]).
        // The check helper passes `num 1.0` typed as Type::dimensionless_scalar()
        // (no stdlib loaded), so couple(1.0) → Applied("Coupling",[dimensionless_scalar]).
        // (task #4605 ε: couple is args-aware.)
        check(
            "couple",
            1,
            Type::applied("Coupling", vec![Type::dimensionless_scalar()]),
        );
        // JointBinding → JointBinding.
        check("bind", 2, Type::StructureRef("JointBinding".to_string()));
        // Joint Jacobian → JacobianColumn (task 6102: dpose/dq, not a Twist).
        check(
            "joint_jacobian",
            1,
            Type::StructureRef("JacobianColumn".to_string()),
        );
    }

    /// `TraitStaticCall` dispatch arm (task η 3945) — after the placeholder is
    /// replaced with real dispatch, calling `C::make()` where trait `C` is unknown
    /// must emit exactly one unknown-trait-static-fn diagnostic.
    ///
    /// ## What this test pins (post-η)
    ///
    /// * Exactly one error fires (the "unknown static function" diagnostic).
    /// * The message does NOT contain "not yet supported" (placeholder text gone).
    /// * The message references the trait name `C` or method `make`.
    ///
    /// RED until step-4 of task η implements the real dispatch arm.
    #[test]
    fn trait_static_call_unknown_trait_emits_unknown_fn_diagnostic() {
        use reify_core::Severity;
        use reify_test_support::compile_source;

        // `C::make()` — trait `C` does not exist in this module.  The real dispatch
        // arm should emit an unknown-static-fn error, NOT "not yet supported".
        let source = "pub structure A { let s : Real = C::make() }";
        let compiled = compile_source(source);
        let errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert_eq!(
            errors.len(),
            1,
            "TraitStaticCall: expected exactly one error for unknown trait 'C', \
             got: {:?}",
            errors.iter().map(|d| &d.message).collect::<Vec<_>>()
        );
        assert!(
            !errors[0].message.contains("not yet supported"),
            "TraitStaticCall: placeholder 'not yet supported' text must be gone; \
             got: {:?}",
            errors[0].message
        );
        assert!(
            errors[0].message.contains("C") || errors[0].message.contains("make"),
            "TraitStaticCall: diagnostic should name the unknown trait/method; \
             got: {:?}",
            errors[0].message
        );
    }

    /// `TraitMethodCall` anti-cascade arm (task γ placeholder → task ζ=3941 real
    /// dispatch).
    ///
    /// With ζ's instance dispatch implemented (this commit's sibling work), the
    /// obsolete "not yet supported (task δ/ζ)" placeholder text is GONE. When the
    /// receiver is itself unresolved (`pin` is undeclared in `A`), the dispatch
    /// arm compiles the object to a poison `Type::Error` value and the
    /// `Type::Error => return …` arm propagates EXACTLY the upstream
    /// "unresolved name" error — no placeholder, and no cascading second
    /// diagnostic. (Updated from the former keep-green placeholder test that
    /// asserted the now-removed "not yet supported" message.)
    #[test]
    fn trait_method_call_poison_receiver_propagates_without_placeholder() {
        use reify_core::Severity;
        use reify_test_support::compile_source;

        // `pin` is undeclared, so the receiver compiles to a poison `Type::Error`
        // value; the dispatch arm's anti-cascade arm propagates without a new error.
        let source2 = "pub structure A { let w = pin.(C::area)() }";
        let compiled2 = compile_source(source2);
        let errors2: Vec<_> = compiled2
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert_eq!(
            errors2.len(),
            1,
            "TraitMethodCall: a poison receiver should yield exactly one (upstream) \
             error with no cascade, got: {:?}",
            errors2.iter().map(|d| &d.message).collect::<Vec<_>>()
        );
        assert!(
            !errors2[0].message.contains("not yet supported"),
            "TraitMethodCall: the obsolete 'not yet supported' placeholder must be \
             gone now that ζ implements instance dispatch; got: {:?}",
            errors2[0].message
        );
        assert!(
            errors2[0].message.contains("pin"),
            "TraitMethodCall: the single error should be the upstream unresolved \
             receiver `pin`, got: {:?}",
            errors2[0].message
        );
    }

    /// ε-phase lowering contract: the match compiler correctly maps AST patterns to
    /// structured `CompiledPattern` values:
    /// `MatchPattern::Wildcard` → `CompiledPattern::Wildcard` and
    /// `MatchPattern::VariantBind { name, binders }` → `CompiledPattern::VariantBind { name, binders }`
    /// where each binder entry is a `(field_name, ValueCellId)` pair freshly allocated
    /// for this arm (ε wires binder cell allocation).
    ///
    /// `MatchPattern::Variant` is already exercised by existing compiler tests
    /// (constructor_hash_tests, geometry tests).  This test pins the structured ε
    /// lowering so a regression — e.g. accidentally emitting a bare string, dropping
    /// the Wildcard variant, carrying over the wrong tag name, or dropping binder cells
    /// — would be caught before silently breaking exhaustiveness checking or
    /// variant-validation downstream.
    #[test]
    fn gamma_lowering_wildcard_and_variantbind_produce_compiled_patterns() {
        use reify_ir::{CompiledExprKind, CompiledPattern};

        let sp = SourceSpan::prelude();
        let num = |v: f64| reify_ast::Expr {
            kind: reify_ast::ExprKind::NumberLiteral {
                value: v,
                is_real: false,
            },
            span: sp,
        };

        let arms = vec![
            // arm0: Wildcard → CompiledPattern::Wildcard
            reify_ast::MatchArm {
                patterns: vec![reify_ast::MatchPattern::Wildcard],
                body: num(0.0),
                span: sp,
            },
            // arm1: VariantBind → CompiledPattern::VariantBind{name, binders} (ε wires cells)
            reify_ast::MatchArm {
                patterns: vec![reify_ast::MatchPattern::VariantBind {
                    name: "Circle".to_string(),
                    binders: vec![("radius".to_string(), "r".to_string())],
                }],
                body: num(1.0),
                span: sp,
            },
        ];
        let expr = reify_ast::Expr {
            kind: reify_ast::ExprKind::Match {
                discriminant: Box::new(num(0.0)),
                arms,
            },
            span: sp,
        };

        let scope = CompilationScope::new("S");
        let mut diags: Vec<Diagnostic> = vec![];
        let result = compile_expr(&expr, &scope, &[], &[], &mut diags);

        let CompiledExprKind::Match { arms: compiled_arms, .. } = &result.kind else {
            panic!("expected CompiledExprKind::Match, got: {:?}", result.kind);
        };
        assert_eq!(compiled_arms.len(), 2);
        assert_eq!(
            compiled_arms[0].patterns,
            vec![CompiledPattern::Wildcard],
            "Wildcard should produce CompiledPattern::Wildcard, got: {:?}",
            compiled_arms[0].patterns,
        );
        // ε: VariantBind must produce VariantBind (not Variant); binder field name "radius".
        let CompiledPattern::VariantBind { name, binders } = &compiled_arms[1].patterns[0] else {
            panic!(
                "VariantBind {{ name: \"Circle\", binders: [(\"radius\", \"r\")] }} \
                 should produce CompiledPattern::VariantBind, got: {:?}",
                compiled_arms[1].patterns,
            );
        };
        assert_eq!(name, "Circle", "VariantBind tag name mismatch");
        assert_eq!(binders.len(), 1, "expected exactly one binder for \"radius\", got: {:?}", binders);
        assert_eq!(binders[0].0, "radius", "binder field name mismatch");
    }

    /// ε binder-in-scope contract: when a VariantBind arm body references the bound
    /// name (e.g. `r`), it must compile to a `CompiledExprKind::ValueRef` pointing at
    /// the binder's freshly-allocated `ValueCellId` — proving the cell is brought into
    /// the arm scope by the match compiler.
    ///
    /// RED today: the γ-phase match arm degrades `VariantBind` to `Variant` (binders
    /// dropped), so an `Ident("r")` body compiles to an "unresolved name" error
    /// instead of a `ValueRef`.
    #[test]
    fn variantbind_binder_brought_into_arm_scope() {
        use reify_ir::{CompiledExprKind, CompiledPattern};

        let sp = SourceSpan::prelude();
        let num = |v: f64| reify_ast::Expr {
            kind: reify_ast::ExprKind::NumberLiteral {
                value: v,
                is_real: false,
            },
            span: sp,
        };
        let ident = |n: &str| reify_ast::Expr {
            kind: reify_ast::ExprKind::Ident(n.to_string()),
            span: sp,
        };

        // arm0: wildcard → 0.0 (provides a body for the non-binding arm)
        // arm1: Circle{radius: r} → r  (body is just the bound identifier)
        let arms = vec![
            reify_ast::MatchArm {
                patterns: vec![reify_ast::MatchPattern::Wildcard],
                body: num(0.0),
                span: sp,
            },
            reify_ast::MatchArm {
                patterns: vec![reify_ast::MatchPattern::VariantBind {
                    name: "Circle".to_string(),
                    binders: vec![("radius".to_string(), "r".to_string())],
                }],
                body: ident("r"),
                span: sp,
            },
        ];
        let expr = reify_ast::Expr {
            kind: reify_ast::ExprKind::Match {
                discriminant: Box::new(num(0.0)),
                arms,
            },
            span: sp,
        };

        let scope = CompilationScope::new("S");
        let mut diags: Vec<Diagnostic> = vec![];
        let result = compile_expr(&expr, &scope, &[], &[], &mut diags);

        let CompiledExprKind::Match { arms: compiled_arms, .. } = &result.kind else {
            panic!("expected CompiledExprKind::Match");
        };
        // Extract the binder cell from arm1's pattern.
        let CompiledPattern::VariantBind { binders, .. } = &compiled_arms[1].patterns[0] else {
            panic!(
                "arm1 pattern must be VariantBind with a binder cell; got: {:?}",
                compiled_arms[1].patterns,
            );
        };
        assert_eq!(binders.len(), 1, "expected one binder");
        let binder_cell = &binders[0].1;

        // The arm body (Ident "r") must compile to a ValueRef pointing at the binder cell.
        let CompiledExprKind::ValueRef(ref_cell) = &compiled_arms[1].body.kind else {
            panic!(
                "arm body (Ident \"r\") must compile to ValueRef(binder_cell); \
                 got: {:?}\ndiags: {:?}",
                compiled_arms[1].body.kind,
                diags,
            );
        };
        assert_eq!(
            ref_cell, binder_cell,
            "body ValueRef must point at the binder cell"
        );
    }
    // ── task-4342 step-3a: StructureInstanceCtor.lets collected at lowering ───

    /// Build a `TopologyTemplate` with both Param and Let value_cells.
    /// Params: nominal (Real), upper_deviation (Real), lower_deviation (Real).
    /// Lets:   upper_limit = ValueRef("nominal") + ValueRef("upper_deviation")
    ///         lower_limit = ValueRef("nominal") - ValueRef("lower_deviation")
    fn sct_template_with_lets(
        name: &str,
        params: &[(&str, Option<CompiledExpr>)],
        lets: &[(&str, CompiledExpr)],
    ) -> crate::types::TopologyTemplate {
        let mut value_cells: Vec<crate::types::ValueCellDecl> = params
            .iter()
            .map(|(pname, default)| crate::types::ValueCellDecl {
                id: ValueCellId::new(name, *pname),
                kind: crate::types::ValueCellKind::Param,
                visibility: crate::types::Visibility::Public,
                is_aux: false,
                cell_type: Type::dimensionless_scalar(),
                default_expr: default.clone(),
                solver_hints: vec![],
                span: SourceSpan::prelude(),
            })
            .collect();
        for (lname, let_expr) in lets {
            value_cells.push(crate::types::ValueCellDecl {
                id: ValueCellId::new(name, *lname),
                kind: crate::types::ValueCellKind::Let,
                visibility: crate::types::Visibility::Public,
                is_aux: false,
                cell_type: let_expr.result_type.clone(),
                default_expr: Some(let_expr.clone()),
                solver_hints: vec![],
                span: SourceSpan::prelude(),
            });
        }
        crate::types::TopologyTemplate {
            name: name.to_string(),
            doc: None,
            entity_kind: crate::types::EntityKind::Structure,
            visibility: crate::types::Visibility::Public,
            type_params: vec![],
            trait_bounds: vec![],
            value_cells,
            constraints: vec![],
            realizations: vec![],
            sub_components: vec![],
            relations: vec![],
            ports: vec![],
            connections: vec![],
            guarded_groups: vec![],
            structure_controlling: std::collections::HashSet::new(),
            objective: None,
            meta: std::collections::HashMap::new(),
            content_hash: ContentHash(0),
            is_recursive: false,
            annotations: vec![],
            pragmas: vec![],
            match_arm_groups: vec![],
            forall_templates: vec![],
            assoc_fns: vec![],
            assoc_types: vec![],
        }
    }

    // ── task-4701 step-1 RED: Engagement classifier tests ────────────────────
    // These fail to compile because `Engagement`, `list_engagement`,
    // `set_engagement`, and `map_engagement` do not exist yet.

    #[test]
    fn list_engagement_not_engaged_on_none() {
        assert_eq!(list_engagement(None), Engagement::<&Type>::NotEngaged);
    }

    #[test]
    fn list_engagement_resolve_on_matching_list() {
        let ty = Type::List(Box::new(Type::Int));
        let elem = Type::Int;
        assert_eq!(list_engagement(Some(&ty)), Engagement::Resolve(&elem));
    }

    #[test]
    fn list_engagement_kind_mismatch_on_non_list() {
        let ty = Type::Int;
        assert_eq!(list_engagement(Some(&ty)), Engagement::<&Type>::KindMismatch);
    }

    #[test]
    fn set_engagement_not_engaged_on_none() {
        assert_eq!(set_engagement(None), Engagement::<&Type>::NotEngaged);
    }

    #[test]
    fn set_engagement_resolve_on_matching_set() {
        let ty = Type::Set(Box::new(Type::Int));
        let elem = Type::Int;
        assert_eq!(set_engagement(Some(&ty)), Engagement::Resolve(&elem));
    }

    #[test]
    fn set_engagement_kind_mismatch_on_non_set() {
        let ty = Type::Int;
        assert_eq!(set_engagement(Some(&ty)), Engagement::<&Type>::KindMismatch);
    }

    #[test]
    fn map_engagement_not_engaged_on_none() {
        assert_eq!(map_engagement(None), Engagement::<(&Type, &Type)>::NotEngaged);
    }

    #[test]
    fn map_engagement_resolve_on_matching_map() {
        let ty = Type::Map(Box::new(Type::String), Box::new(Type::Int));
        let k = Type::String;
        let v = Type::Int;
        assert_eq!(map_engagement(Some(&ty)), Engagement::Resolve((&k, &v)));
    }

    #[test]
    fn map_engagement_kind_mismatch_on_non_map() {
        let ty = Type::List(Box::new(Type::Int));
        assert_eq!(map_engagement(Some(&ty)), Engagement::<(&Type, &Type)>::KindMismatch);
    }
    // ── end task-4701 step-1 ─────────────────────────────────────────────────

    /// step_3a RED: compiling a FunctionCall to a template with Let cells must
    /// produce a StructureInstanceCtor whose `lets` list the Let members in
    /// declaration order with non-empty compiled exprs.
    ///
    /// RED on current base: `lets` is Vec::new() (step_4 will populate it).
    #[test]
    fn structure_def_with_let_cells_lowering_emits_lets_in_ctor() {
        // Build a DimensionalTolerance-shaped template:
        //   param nominal, param upper_deviation
        //   let upper_limit = ValueRef(nominal) + ValueRef(upper_deviation)
        let ref_nominal =
            CompiledExpr::value_ref(ValueCellId::new("DimTol", "nominal"), Type::dimensionless_scalar());
        let ref_upper_dev =
            CompiledExpr::value_ref(ValueCellId::new("DimTol", "upper_deviation"), Type::dimensionless_scalar());
        let upper_limit_expr =
            CompiledExpr::binop(BinOp::Add, ref_nominal.clone(), ref_upper_dev.clone(), Type::dimensionless_scalar());

        let tmpl = sct_template_with_lets(
            "DimTol",
            &[
                ("nominal", None),
                ("upper_deviation", None),
            ],
            &[("upper_limit", upper_limit_expr.clone())],
        );

        let mut registry: std::collections::HashMap<String, &crate::types::TopologyTemplate> =
            std::collections::HashMap::new();
        registry.insert("DimTol".to_string(), &tmpl);
        let mut scope = CompilationScope::new("Host");
        scope.is_entity_scope = true;
        scope.set_template_registry(&registry);

        let mut diags: Vec<Diagnostic> = vec![];
        // Call DimTol(5.0, 0.02) — both params supplied as positional args.
        let result = compile_expr(
            &call_expr("DimTol", vec![num_expr(5.0), num_expr(0.02)]),
            &scope,
            &[],
            &[],
            &mut diags,
        );

        // Must lower to StructureInstanceCtor.
        match &result.kind {
            CompiledExprKind::StructureInstanceCtor { ordered_args, defaults, lets, .. } => {
                assert_eq!(ordered_args.len(), 2, "both params supplied as ordered_args");
                assert!(defaults.is_empty(), "no uncovered defaults");
                // RED: currently lets is Vec::new() because step_4 is not yet done.
                assert_eq!(
                    lets.len(), 1,
                    "one Let cell (upper_limit) must be present in the ctor; got {} lets: {:?}",
                    lets.len(),
                    lets.iter().map(|(n, _)| n).collect::<Vec<_>>()
                );
                assert_eq!(lets[0].0, "upper_limit", "Let member name must be upper_limit");
                // The let expr must be non-trivial (not just Undef or Error).
                assert_ne!(
                    lets[0].1.result_type,
                    Type::Error,
                    "let expr result_type must not be Error (should be Real)"
                );
            }
            other => panic!("expected StructureInstanceCtor, got {:?}", other),
        }
    }

    // ── task-4701 test helpers ────────────────────────────────────────────────

    fn list_lit_expr(elems: Vec<reify_ast::Expr>) -> reify_ast::Expr {
        reify_ast::Expr {
            kind: reify_ast::ExprKind::ListLiteral(elems),
            span: SourceSpan::prelude(),
        }
    }

    fn set_lit_expr(elems: Vec<reify_ast::Expr>) -> reify_ast::Expr {
        reify_ast::Expr {
            kind: reify_ast::ExprKind::SetLiteral(elems),
            span: SourceSpan::prelude(),
        }
    }

    fn map_lit_expr(entries: Vec<(reify_ast::Expr, reify_ast::Expr)>) -> reify_ast::Expr {
        reify_ast::Expr {
            kind: reify_ast::ExprKind::MapLiteral(entries),
            span: SourceSpan::prelude(),
        }
    }

    fn bool_lit_expr(b: bool) -> reify_ast::Expr {
        reify_ast::Expr {
            kind: reify_ast::ExprKind::BoolLiteral(b),
            span: SourceSpan::prelude(),
        }
    }

    fn string_lit_expr(s: &str) -> reify_ast::Expr {
        reify_ast::Expr {
            kind: reify_ast::ExprKind::StringLiteral(s.to_string()),
            span: SourceSpan::prelude(),
        }
    }

    // ── task-4701 step-3 RED: List-arm tests via compile_expr_guarded_with_expected
    // Fails to compile until step-4 introduces the function.

    #[test]
    fn list_arm_engaged_empty_resolves_to_expected_elem_no_warning() {
        let scope = CompilationScope::new("S");
        let expr = list_lit_expr(vec![]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::List(Box::new(Type::Int));
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(result.result_type, Type::List(Box::new(Type::Int)));
        assert!(diags.is_empty(), "engaged empty list must produce no warnings, got: {:?}", diags);
    }

    #[test]
    fn list_arm_none_empty_warns_and_defaults_to_real() {
        let scope = CompilationScope::new("S");
        let expr = list_lit_expr(vec![]);
        let mut diags: Vec<Diagnostic> = vec![];
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, None,
        );
        assert_eq!(result.result_type, Type::List(Box::new(Type::dimensionless_scalar())));
        assert_eq!(diags.len(), 1, "expected exactly one warning for unresolved empty list, got: {:?}", diags);
        assert!(
            diags[0].message.contains("cannot infer element type of empty list"),
            "warning must mention 'cannot infer element type of empty list', got: {:?}",
            diags[0].message,
        );
    }
    // ── end task-4701 step-3 ─────────────────────────────────────────────────

    // ── task-4701 step-5 RED: List recursion + §11 scope-guard tests ─────────
    // These fail RED until step-6 pushes expected_elem into child compilation.

    #[test]
    fn list_arm_engaged_nested_empty_resolves_inner_elem_type() {
        // [[]] with expected List<List<Int>> → inner [] must resolve to List<Int> (no warning)
        let scope = CompilationScope::new("S");
        let inner_empty = list_lit_expr(vec![]);
        let outer = list_lit_expr(vec![inner_empty]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::List(Box::new(Type::List(Box::new(Type::Int))));
        let result = compile_expr_guarded_with_expected(
            &outer, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(result.result_type, Type::List(Box::new(Type::List(Box::new(Type::Int)))));
        assert!(diags.is_empty(), "nested empty list must produce no warnings, got: {:?}", diags);
    }

    #[test]
    fn list_arm_engaged_non_empty_uses_actual_child_type_not_expected() {
        // [true] with expected List<Int> → result is List<Bool> (§11: no enforcement)
        let scope = CompilationScope::new("S");
        let list_expr = list_lit_expr(vec![bool_lit_expr(true)]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::List(Box::new(Type::Int));
        let result = compile_expr_guarded_with_expected(
            &list_expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(result.result_type, Type::List(Box::new(Type::Bool)));
        assert!(diags.is_empty(), "non-empty engaged list must produce no warnings, got: {:?}", diags);
    }
    // ── end task-4701 step-5 ─────────────────────────────────────────────────

    // ── task-4701 step-7 RED: SetLiteral-arm tests ───────────────────────────
    // RED until step-8 wires set_engagement into the SetLiteral arm.

    #[test]
    fn set_arm_engaged_empty_resolves_to_expected_elem_no_warning() {
        let scope = CompilationScope::new("S");
        let expr = set_lit_expr(vec![]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Set(Box::new(Type::Int));
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(result.result_type, Type::Set(Box::new(Type::Int)));
        assert!(diags.is_empty(), "engaged empty set must produce no warnings, got: {:?}", diags);
    }

    #[test]
    fn set_arm_engaged_nested_empty_list_elem_resolves() {
        // set{ [] } with expected Set<List<Int>> → inner [] resolves to List<Int>, no warning
        let scope = CompilationScope::new("S");
        let inner_empty = list_lit_expr(vec![]);
        let expr = set_lit_expr(vec![inner_empty]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Set(Box::new(Type::List(Box::new(Type::Int))));
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(result.result_type, Type::Set(Box::new(Type::List(Box::new(Type::Int)))));
        assert!(diags.is_empty(), "engaged set with nested empty list must produce no warnings, got: {:?}", diags);
    }

    #[test]
    fn set_arm_engaged_non_empty_uses_actual_child_type_not_expected() {
        // set{true} with expected Set<Int> → result is Set<Bool> (§11: no enforcement), no diag
        let scope = CompilationScope::new("S");
        let expr = set_lit_expr(vec![bool_lit_expr(true)]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Set(Box::new(Type::Int));
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(result.result_type, Type::Set(Box::new(Type::Bool)));
        assert!(diags.is_empty(), "non-empty engaged set must produce no warnings, got: {:?}", diags);
    }

    #[test]
    fn set_arm_none_empty_warns_and_defaults_to_real() {
        let scope = CompilationScope::new("S");
        let expr = set_lit_expr(vec![]);
        let mut diags: Vec<Diagnostic> = vec![];
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, None,
        );
        assert_eq!(result.result_type, Type::Set(Box::new(Type::dimensionless_scalar())));
        assert_eq!(diags.len(), 1, "expected exactly one warning for unresolved empty set, got: {:?}", diags);
        assert!(
            diags[0].message.contains("cannot infer element type of empty set"),
            "warning must mention 'cannot infer element type of empty set', got: {:?}",
            diags[0].message,
        );
    }
    // ── end task-4701 step-7 ─────────────────────────────────────────────────

    // ── task-4701 step-9 RED: MapLiteral-arm tests ───────────────────────────
    // RED until step-10 wires map_engagement into the MapLiteral arm.

    #[test]
    fn map_arm_engaged_empty_resolves_to_expected_key_val_no_warning() {
        // empty map with expected Map<String, Int> → no warning, result is Map<String, Int>
        let scope = CompilationScope::new("S");
        let expr = map_lit_expr(vec![]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Map(Box::new(Type::String), Box::new(Type::Int));
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(result.result_type, Type::Map(Box::new(Type::String), Box::new(Type::Int)));
        assert!(diags.is_empty(), "engaged empty map must produce no warnings, got: {:?}", diags);
    }

    #[test]
    fn map_arm_engaged_value_nested_empty_list_resolves() {
        // map{"k": []} with expected Map<String, List<Int>> → value [] resolves to List<Int>, no warning
        let scope = CompilationScope::new("S");
        let key = string_lit_expr("k");
        let val = list_lit_expr(vec![]);
        let expr = map_lit_expr(vec![(key, val)]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Map(Box::new(Type::String), Box::new(Type::List(Box::new(Type::Int))));
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(
            result.result_type,
            Type::Map(Box::new(Type::String), Box::new(Type::List(Box::new(Type::Int)))),
        );
        assert!(diags.is_empty(), "engaged map with nested empty list value must produce no warnings, got: {:?}", diags);
    }

    #[test]
    fn map_arm_engaged_non_empty_uses_actual_child_types_not_expected() {
        // map{"k": true} with expected Map<String, Int> → result is Map<String, Bool>
        // (§11: no enforcement on non-empty engaged literals), no diag
        let scope = CompilationScope::new("S");
        let key = string_lit_expr("k");
        let val = bool_lit_expr(true);
        let expr = map_lit_expr(vec![(key, val)]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Map(Box::new(Type::String), Box::new(Type::Int));
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(
            result.result_type,
            Type::Map(Box::new(Type::String), Box::new(Type::Bool)),
        );
        assert!(diags.is_empty(), "non-empty engaged map must produce no warnings, got: {:?}", diags);
    }

    #[test]
    fn map_arm_none_empty_warns_and_defaults_to_string_real() {
        // None empty map → warn at key step, key defaults to String, val to Real
        let scope = CompilationScope::new("S");
        let expr = map_lit_expr(vec![]);
        let mut diags: Vec<Diagnostic> = vec![];
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, None,
        );
        assert_eq!(
            result.result_type,
            Type::Map(Box::new(Type::String), Box::new(Type::dimensionless_scalar())),
        );
        assert_eq!(diags.len(), 1, "expected exactly one warning for unresolved empty map, got: {:?}", diags);
        assert!(
            diags[0].message.contains("cannot infer key type of empty map"),
            "warning must mention 'cannot infer key type of empty map', got: {:?}",
            diags[0].message,
        );
    }
    // ── end task-4701 step-9 ─────────────────────────────────────────────────

    // ── task-4702 step-1 RED: KindMismatch arm CollectionLiteralKindMismatch tests ──
    // RED today: the merged KindMismatch|NotEngaged arm emits no error.
    // Empty literal → emits "cannot infer element type" warning (code=None).
    // Non-empty literal → emits nothing (0 diagnostics).
    // β step-2 splits the KindMismatch arm to emit exactly one
    // CollectionLiteralKindMismatch error and suppress the warning.

    #[test]
    fn list_arm_kind_mismatch_error_empty() {
        // [] with expected Int (not List<_>) → exactly one CollectionLiteralKindMismatch error;
        // result_type is the natural default List<dimensionless_scalar> (no Type::Error poison).
        let scope = CompilationScope::new("S");
        let expr = list_lit_expr(vec![]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Int; // kind mismatch: Int ≠ List<_>
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(
            result.result_type,
            Type::List(Box::new(Type::dimensionless_scalar())),
            "result_type must be the natural default (no Type::Error poison), got: {:?}",
            result.result_type,
        );
        assert_eq!(diags.len(), 1, "expected exactly one diagnostic, got: {:?}", diags);
        assert_eq!(
            diags[0].code,
            Some(DiagnosticCode::CollectionLiteralKindMismatch),
            "expected CollectionLiteralKindMismatch code, got: {:?}",
            diags[0].code,
        );
        assert_eq!(
            diags[0].severity,
            Severity::Error,
            "expected Severity::Error, got: {:?}",
            diags[0].severity,
        );
        assert!(
            diags[0].message.contains("cannot satisfy annotation"),
            "message must contain 'cannot satisfy annotation', got: {:?}",
            diags[0].message,
        );
        assert!(
            !diags[0].labels.is_empty() && diags[0].labels[0].span == SourceSpan::prelude(),
            "label span must equal expr.span (prelude), got: {:?}",
            diags[0].labels,
        );
    }

    #[test]
    fn list_arm_kind_mismatch_error_nonempty() {
        // [true] with expected Int (not List<_>) → exactly one CollectionLiteralKindMismatch error.
        let scope = CompilationScope::new("S");
        let expr = list_lit_expr(vec![bool_lit_expr(true)]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Int; // kind mismatch: Int ≠ List<_>
        let _ = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(diags.len(), 1, "expected exactly one diagnostic, got: {:?}", diags);
        assert_eq!(
            diags[0].code,
            Some(DiagnosticCode::CollectionLiteralKindMismatch),
            "expected CollectionLiteralKindMismatch code, got: {:?}",
            diags[0].code,
        );
        assert_eq!(diags[0].severity, Severity::Error);
        assert!(
            diags[0].message.contains("cannot satisfy annotation"),
            "message must contain 'cannot satisfy annotation', got: {:?}",
            diags[0].message,
        );
        assert!(
            !diags[0].labels.is_empty() && diags[0].labels[0].span == SourceSpan::prelude(),
            "label span must equal expr.span (prelude), got: {:?}",
            diags[0].labels,
        );
    }

    #[test]
    fn set_arm_kind_mismatch_error_empty() {
        // set{} with expected List<Int> (not Set<_>) → exactly one CollectionLiteralKindMismatch error;
        // result_type is the natural default Set<dimensionless_scalar> (no Type::Error poison).
        let scope = CompilationScope::new("S");
        let expr = set_lit_expr(vec![]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::List(Box::new(Type::Int)); // kind mismatch: List ≠ Set<_>
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(
            result.result_type,
            Type::Set(Box::new(Type::dimensionless_scalar())),
            "result_type must be the natural default (no Type::Error poison), got: {:?}",
            result.result_type,
        );
        assert_eq!(diags.len(), 1, "expected exactly one diagnostic, got: {:?}", diags);
        assert_eq!(
            diags[0].code,
            Some(DiagnosticCode::CollectionLiteralKindMismatch),
            "expected CollectionLiteralKindMismatch code, got: {:?}",
            diags[0].code,
        );
        assert_eq!(diags[0].severity, Severity::Error);
        assert!(
            diags[0].message.contains("cannot satisfy annotation"),
            "message must contain 'cannot satisfy annotation', got: {:?}",
            diags[0].message,
        );
        assert!(
            !diags[0].labels.is_empty() && diags[0].labels[0].span == SourceSpan::prelude(),
            "label span must equal expr.span (prelude), got: {:?}",
            diags[0].labels,
        );
    }

    #[test]
    fn set_arm_kind_mismatch_error_nonempty() {
        // set{true} with expected List<Int> (not Set<_>) → exactly one CollectionLiteralKindMismatch error.
        let scope = CompilationScope::new("S");
        let expr = set_lit_expr(vec![bool_lit_expr(true)]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::List(Box::new(Type::Int)); // kind mismatch: List ≠ Set<_>
        let _ = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(diags.len(), 1, "expected exactly one diagnostic, got: {:?}", diags);
        assert_eq!(
            diags[0].code,
            Some(DiagnosticCode::CollectionLiteralKindMismatch),
            "expected CollectionLiteralKindMismatch code, got: {:?}",
            diags[0].code,
        );
        assert_eq!(diags[0].severity, Severity::Error);
        assert!(
            diags[0].message.contains("cannot satisfy annotation"),
            "message must contain 'cannot satisfy annotation', got: {:?}",
            diags[0].message,
        );
        assert!(
            !diags[0].labels.is_empty() && diags[0].labels[0].span == SourceSpan::prelude(),
            "label span must equal expr.span (prelude), got: {:?}",
            diags[0].labels,
        );
    }

    #[test]
    fn map_arm_kind_mismatch_error_empty() {
        // map{} with expected Int (not Map<_,_>) → exactly one CollectionLiteralKindMismatch error;
        // result_type is the natural default Map<String, dimensionless_scalar> (no Type::Error poison).
        let scope = CompilationScope::new("S");
        let expr = map_lit_expr(vec![]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Int; // kind mismatch: Int ≠ Map<_,_>
        let result = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(
            result.result_type,
            Type::Map(Box::new(Type::String), Box::new(Type::dimensionless_scalar())),
            "result_type must be the natural default (no Type::Error poison), got: {:?}",
            result.result_type,
        );
        assert_eq!(diags.len(), 1, "expected exactly one diagnostic, got: {:?}", diags);
        assert_eq!(
            diags[0].code,
            Some(DiagnosticCode::CollectionLiteralKindMismatch),
            "expected CollectionLiteralKindMismatch code, got: {:?}",
            diags[0].code,
        );
        assert_eq!(diags[0].severity, Severity::Error);
        assert!(
            diags[0].message.contains("cannot satisfy annotation"),
            "message must contain 'cannot satisfy annotation', got: {:?}",
            diags[0].message,
        );
        assert!(
            !diags[0].labels.is_empty() && diags[0].labels[0].span == SourceSpan::prelude(),
            "label span must equal expr.span (prelude), got: {:?}",
            diags[0].labels,
        );
    }

    #[test]
    fn map_arm_kind_mismatch_error_nonempty() {
        // map{"k": true} with expected Int (not Map<_,_>) → exactly one CollectionLiteralKindMismatch error.
        let scope = CompilationScope::new("S");
        let expr = map_lit_expr(vec![(string_lit_expr("k"), bool_lit_expr(true))]);
        let mut diags: Vec<Diagnostic> = vec![];
        let expected = Type::Int; // kind mismatch: Int ≠ Map<_,_>
        let _ = compile_expr_guarded_with_expected(
            &expr, &scope, &[], &[], &mut diags, None, &mut 0, Some(&expected),
        );
        assert_eq!(diags.len(), 1, "expected exactly one diagnostic, got: {:?}", diags);
        assert_eq!(
            diags[0].code,
            Some(DiagnosticCode::CollectionLiteralKindMismatch),
            "expected CollectionLiteralKindMismatch code, got: {:?}",
            diags[0].code,
        );
        assert_eq!(diags[0].severity, Severity::Error);
        assert!(
            diags[0].message.contains("cannot satisfy annotation"),
            "message must contain 'cannot satisfy annotation', got: {:?}",
            diags[0].message,
        );
        assert!(
            !diags[0].labels.is_empty() && diags[0].labels[0].span == SourceSpan::prelude(),
            "label span must equal expr.span (prelude), got: {:?}",
            diags[0].labels,
        );
    }
    // ── end task-4702 step-1 ─────────────────────────────────────────────────

    /// End-to-end compile-pipeline test for the Mul/Div operand-kind guard
    /// (task compiler-type-hygiene β2, `E_ArithOperandKind`): a concrete,
    /// runtime-unsupported operand pairing — a struct instance × a struct
    /// instance, one of the `Type::StructureRef`/`Type::Applied`/`Type::Union`
    /// kinds the guard above deliberately does NOT skip (see its doc comment:
    /// "correctly hard-erroring on them is this task's entire purpose, not a
    /// regression") — must actually reach the guard through the full
    /// `compile_source` pipeline (parse → resolve → `compile_binop`), not
    /// just the unit-level `infer_mul_div_result` partition exercised in
    /// `type_compat.rs`'s test module. Mirrors
    /// `undef_literal_compile_tests.rs`'s `get_let_expr`-based pattern for
    /// inspecting a compiled `let` binding's `result_type` directly, via
    /// `get_let_expr_in` (this module declares two structure defs, so the
    /// template is looked up by name rather than relying on "first template").
    #[test]
    fn struct_times_struct_emits_arith_operand_kind_and_poisons_result() {
        use reify_test_support::{compile_source, get_let_expr_in};

        let source = r#"
structure def Widget {
    param width : Real = 3.5
}
structure S {
    param w1 : Widget
    param w2 : Widget
    let a = w1 * w2
}
"#;
        let compiled = compile_source(source);

        // Exactly one ArithOperandKind — the guard's poison-and-emit contract,
        // not just an absence/presence check.
        let arith_count = compiled
            .diagnostics
            .iter()
            .filter(|d| d.code == Some(DiagnosticCode::ArithOperandKind))
            .count();
        assert_eq!(
            arith_count, 1,
            "expected exactly ONE ArithOperandKind for `w1 * w2` (struct × \
             struct, a concrete runtime-unsupported operand kind); got \
             {arith_count}: {:?}",
            compiled.diagnostics
        );

        // The guard must also poison `a`'s static result type to Type::Error
        // (not merely emit a diagnostic beside an unpoisoned type) — this is
        // the anti-cascade half of the contract, unverified by a diagnostics-
        // only assertion.
        let expr = get_let_expr_in(&compiled, "S", "a");
        assert_eq!(
            expr.result_type,
            Type::Error,
            "`w1 * w2` (struct × struct) must poison `a`'s result_type to \
             Type::Error, got: {:?}",
            expr.result_type
        );
    }

    /// End-to-end no-false-positive test for the Mul/Div operand-kind guard,
    /// complementing the hard-error test above: a concrete, runtime-SUPPORTED
    /// operand pairing — two dimensioned `Scalar` params of DIFFERENT
    /// dimensions (`Length` and `Time`) — must reach the guard through the
    /// full `compile_source` pipeline and emit ZERO `ArithOperandKind`, while
    /// the COMBINED dimension `infer_mul_div_result`'s Scalar⊗Scalar arm
    /// computes (pinned at the unit level by
    /// `infer_mul_div_result_scalar_times_scalar_multiplies_dimensions` in
    /// `type_compat.rs`) actually reaches `result_type` unchanged. The
    /// supported partition was previously exercised only at the
    /// `infer_mul_div_result` unit level (never through the real guard's `if
    /// let Some(None)` branch in `compile_binop`) — a diagnostics-only
    /// no-error assertion alone would not catch the guard misfiring on a
    /// `Some` result and falling back to the `Type::Int` placeholder instead
    /// of the correctly-dimensioned type.
    #[test]
    fn scalar_times_scalar_of_different_dimensions_emits_no_arith_operand_kind_and_combines_dimension()
     {
        use reify_test_support::{compile_source, get_let_expr_in};

        let source = r#"
structure S {
    param len : Length
    param t : Time
    let v = len * t
}
"#;
        let compiled = compile_source(source);

        let arith_count = compiled
            .diagnostics
            .iter()
            .filter(|d| d.code == Some(DiagnosticCode::ArithOperandKind))
            .count();
        assert_eq!(
            arith_count, 0,
            "`len * t` (Scalar<Length> * Scalar<Time>, runtime-supported \
             dimension algebra) must NOT emit ArithOperandKind; got \
             {arith_count}: {:?}",
            compiled.diagnostics
        );

        let expr = get_let_expr_in(&compiled, "S", "v");
        assert_eq!(
            expr.result_type,
            Type::Scalar {
                dimension: DimensionVector::LENGTH.mul(&DimensionVector::TIME),
            },
            "`len * t` must produce the correctly-COMBINED Length\u{d7}Time \
             dimension (not a placeholder or poisoned type); got: {:?}",
            expr.result_type
        );
    }

    /// End-to-end anti-cascade SKIP regression for the Mul/Div operand-kind
    /// guard's gradualism, complementing the HARD-ERROR test above:
    /// `Scalar<Q> * Scalar<Q>` inside a dimension-kinded generic fn body —
    /// `Type::ScalarParam("Q")` on both sides, before any call site
    /// substitutes a concrete dimension for `Q` — must NOT emit
    /// `ArithOperandKind` through the real `compile_source` pipeline. Mirrors
    /// `comparison_operand_guard_tests.rs`'s
    /// `scalar_param_order_comparison_in_generic_fn_is_accepted` (the Cmp
    /// guard's sibling regression for the same `std.fields::threshold<D, Q:
    /// Dimension>`-shaped body), but for the Mul/Div guard's own
    /// `is_mul_div_gradualism_skip` check, which was previously exercised only
    /// at the `infer_mul_div_result`/`mul_div_result_or_placeholder` unit
    /// level, never through the actual guard in `compile_binop`.
    #[test]
    fn scalar_param_times_scalar_param_in_generic_fn_emits_no_arith_operand_kind() {
        use reify_test_support::compile_source;

        let source = r#"
fn area<Q: Dimension>(x: Scalar<Q>) -> Scalar<Q> {
    x * x
}
"#;
        let compiled = compile_source(source);

        let arith_count = compiled
            .diagnostics
            .iter()
            .filter(|d| d.code == Some(DiagnosticCode::ArithOperandKind))
            .count();
        assert_eq!(
            arith_count, 0,
            "`Scalar<Q> * Scalar<Q>` inside a generic fn body must NOT emit \
             ArithOperandKind (gradualism skip on ScalarParam operands); got \
             {arith_count}: {:?}",
            compiled.diagnostics
        );

        // Half two of the contract: the guard must not just stay silent, but
        // also must NOT poison — `x * x`'s result_type should propagate the
        // ScalarParam itself (`mul_div_result_or_placeholder`'s skip-set
        // fallback), not collapse to Type::Error nor leak Type::Int.
        let area_fn = compiled
            .functions
            .iter()
            .find(|f| f.name == "area")
            .expect("area function should be compiled");
        assert_eq!(
            area_fn.body.result_expr.result_type,
            Type::ScalarParam("Q".to_string()),
            "`x * x` must propagate ScalarParam(\"Q\"), not poison to \
             Type::Error nor collapse to Type::Int; got: {:?}",
            area_fn.body.result_expr.result_type
        );
    }

    // ── compiler-type-hygiene ε1 step-1 ─────────────────────────────────────

    /// CHARACTERIZATION (compiler-type-hygiene ε1, step-1): `.count` on a
    /// NON-collection receiver types to `Type::Int` with NO diagnostic.
    ///
    /// The collection-aggregation dispatch's `"count" => Type::Int` arm (the
    /// shared fall-through tail, ~expr.rs:4694) is intentionally
    /// receiver-agnostic: per its own doc comment, it returns `Type::Int` for
    /// ANY receiver reaching this arm, not just List/Map/collection-sub
    /// receivers — the forall-count synthesis path relies on this being
    /// unconditional. Every existing `.count` test in the repo
    /// (`collection_compile_tests.rs`, `collection_sub_tests.rs`,
    /// `wrong_receiver_member_tests.rs`) exercises a List/collection-sub
    /// receiver; a plain leaf receiver (e.g. `Type::Int`) has ZERO coverage
    /// today. This is the one true coverage gap the ε1 reshape's grouped
    /// 28-variant tail arm must reproduce byte-for-byte.
    ///
    /// `n : Int` is not one of the 11 "special" receiver classes
    /// (StructureRef/TraitObject/TypeParam/datum/feature), so `n.count`
    /// exercises the reshape's grouped tail arm directly (not a
    /// fall-through residual from one of the special arms).
    #[test]
    fn count_on_non_collection_int_receiver_types_to_int_with_no_diagnostics() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
structure S {
    param n : Int = 5
    let y = n.count
}
"#;
        let m = compile_source(source);

        assert!(
            m.diagnostics.is_empty(),
            "expected zero diagnostics for `n.count` on a plain Int receiver, got: {:?}",
            m.diagnostics
        );

        let expr = get_let_expr(&m, "y");
        assert_eq!(
            expr.result_type,
            Type::Int,
            "expected `n.count` on a Type::Int receiver to type as Type::Int \
             (the receiver-agnostic count arm), got: {:?}",
            expr.result_type
        );
    }

    // ── compiler-type-hygiene ε1 step-3 ─────────────────────────────────────
    //
    // Characterize the fall-through routing into `member_access_aggregation_
    // or_unsupported` (step-2) plus the exact poison wording, ahead of the
    // exhaustive-match conversion (step-6). These are the paths a naive match
    // most easily breaks: the tail's message string, and the three arms whose
    // *residual* (not their happy path) reaches the tail.

    /// True iff `diagnostics` has exactly one `Severity::Error` entry; returns
    /// it. Local equivalent of `wrong_receiver_member_tests.rs`'s
    /// `has_error_code`/`error_count` pair, shaped for these single-diagnostic
    /// pinning tests (reused across all four step-3 tests below).
    ///
    /// Deliberately typed over `&[Diagnostic]` (from `reify_core`, which has
    /// no dependency back onto this crate) rather than `&CompiledModule`:
    /// `reify_test_support` is a dev-dependency that itself depends on
    /// `reify-compiler`, so this crate's OWN `--lib` unit-test binary and the
    /// ordinary rlib `reify_test_support` links against are two separate
    /// compilations — a locally-declared `&CompiledModule` parameter would be
    /// a nominally different (if structurally identical) type from the
    /// `CompiledModule` returned by `reify_test_support::compile_source`, and
    /// the two would not type-check against each other. Passing
    /// `&m.diagnostics` sidesteps this entirely.
    #[track_caller]
    fn the_one_error(diagnostics: &[Diagnostic]) -> &Diagnostic {
        let errors: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert_eq!(
            errors.len(),
            1,
            "expected exactly one Severity::Error diagnostic, got: {:?}",
            diagnostics
        );
        errors[0]
    }

    /// (a) EXACT poison-message pin: an unsupported, non-aggregation member on
    /// a plain (non-special) receiver must emit `member access not yet
    /// supported: .foo` verbatim, with no `DiagnosticCode`. No existing test
    /// pins the exact per-member string — byte-identity (PRD §8 row 12)
    /// requires it, since a naive match conversion could easily reword or
    /// drop the `.{member}` suffix.
    #[test]
    fn unsupported_member_on_plain_receiver_pins_exact_poison_message() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
structure S {
    param n : Int = 5
    let y = n.foo
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.message, "member access not yet supported: .foo",
            "poison message must be byte-identical; got: {:?}",
            err.message
        );
        assert_eq!(
            err.code, None,
            "generic poison-tail diagnostic must carry no DiagnosticCode; got: {:?}",
            err.code
        );

        let expr = get_let_expr(&m, "y");
        assert_eq!(expr.result_type, Type::Error);
    }

    /// (b) `.sum` on a non-List/non-Map receiver must emit
    /// `DiagnosticCode::AggregationReceiverNotCollection` and type as
    /// `Type::Error` (anti-cascade). Mirrors
    /// `wrong_receiver_member_tests.rs::sum_on_non_list_receiver_emits_error`
    /// (a different receiver shape) as an in-file regression net local to the
    /// file being reshaped.
    #[test]
    fn sum_on_non_collection_receiver_emits_aggregation_receiver_not_collection() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
structure S {
    param n : Int = 5
    let y = n.sum
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.code,
            Some(DiagnosticCode::AggregationReceiverNotCollection),
            "expected AggregationReceiverNotCollection; got: {:?}",
            err
        );

        let expr = get_let_expr(&m, "y");
        assert_eq!(expr.result_type, Type::Error);
    }

    /// (c) A datum receiver (`Axis`) accessed with a member that is neither a
    /// recognized datum-projection member (`DATUM_PROJECTION_MEMBERS`) nor a
    /// collection-aggregation member must fall through PAST the datum-
    /// projection arm entirely — that arm only fires for a RECOGNIZED member
    /// (guard: `receiver_is_datum && DATUM_PROJECTION_MEMBERS.contains(...)`)
    /// — to the generic poison tail, NOT `DatumProjectionUnavailable` (that
    /// code is reserved for a recognized-but-inapplicable projection, e.g.
    /// `point.dir`). Proves the datum fall-through residual routes to the
    /// shared tail.
    #[test]
    fn unsupported_member_on_datum_receiver_falls_through_to_poison_tail() {
        use reify_test_support::compile_source;

        let source = r#"
structure S {
    param a : Axis
    let y = a.foo
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.message, "member access not yet supported: .foo",
            "datum fall-through must reach the byte-identical generic poison \
             message; got: {:?}",
            err.message
        );
        assert_eq!(
            err.code, None,
            "must NOT be DatumProjectionUnavailable/Ambiguous (reserved for a \
             recognized member on the wrong datum) nor any other named code; \
             got: {:?}",
            err.code
        );
    }

    /// (d) A `Type::TypeParam`-typed receiver whose compiled object is NOT a
    /// `ValueRef` must fall through the `TypeParam` branch's `if let
    /// CompiledExprKind::ValueRef(..)` guard to the generic poison tail — NOT
    /// `TypeParamMemberNotInBound` (that code requires the ValueRef path to
    /// even run the bound-trait lookup). Proves the TypeParam non-ValueRef
    /// fall-through residual documented at this file's "If the receiver is
    /// not a ValueRef (e.g. a nested expr)" comment.
    ///
    /// Receiver shape: `seals[0]` where `seals : List<T>` is a plain param
    /// (NOT a registered `collection_sub`, so Part A's `<col>[i].member`
    /// pre-check does not intercept it). The general `IndexAccess` arm always
    /// builds a fresh `CompiledExpr::index_access(...)` node — it never
    /// collapses to a flat `ValueRef` — so `seals[0]` carries
    /// `result_type == Type::TypeParam("T")` with `kind = IndexAccess`,
    /// exactly the "nested expr" the fall-through comment anticipates.
    #[test]
    fn typeparam_receiver_via_non_valueref_expr_falls_through_to_poison_tail() {
        use reify_test_support::compile_source;

        let source = r#"
trait Seal {
    param thickness : Length
}

structure def Bearing<T: Seal> {
    param seals : List<T>
    let y = seals[0].thickness
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.message, "member access not yet supported: .thickness",
            "TypeParam-non-ValueRef fall-through must reach the byte-identical \
             generic poison message; got: {:?}",
            err.message
        );
        assert_ne!(
            err.code,
            Some(DiagnosticCode::TypeParamMemberNotInBound),
            "must NOT be classified as TypeParamMemberNotInBound (that requires \
             the ValueRef path); got: {:?}",
            err.code
        );
        assert_eq!(
            err.code, None,
            "generic poison-tail diagnostic must carry no DiagnosticCode; got: {:?}",
            err.code
        );
    }

    // ── compiler-type-hygiene ε1 step-5 ─────────────────────────────────────
    //
    // CHARACTERIZATION of the exhaustive-match "everything else" (28-variant)
    // tail arm, ahead of the step-6 conversion to `match &compiled_obj.result_type`.
    // Step-1 already pinned the tail for a plain `Type::Int` receiver; step-3
    // pinned the three special-arm fall-through residuals. These tests add one
    // more representative receiver from each of the remaining tail-routed
    // `Type` shapes (named-string, unit-with-Box-inner ×2, two-arg
    // parameterized, and the Map-vs-List aggregation contrast) so the step-6
    // grouped 28-variant match arm has a byte-identical target for the whole
    // class, not just the single Int receiver step-1 covers.

    /// `Type::Enum(String)` receiver: an unsupported member falls to the
    /// poison tail with the byte-identical generic message; `.count` stays
    /// the receiver-agnostic `Type::Int` arm.
    #[test]
    fn enum_receiver_routes_to_tail_poison_and_count_arm() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
enum Shape { Round, Square, Hex }

structure S {
    param s : Shape = Shape.Round
    let y = s.foo
    let z = s.count
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.message, "member access not yet supported: .foo",
            "Enum receiver must fall through to the byte-identical generic \
             poison message; got: {:?}",
            err.message
        );
        assert_eq!(get_let_expr(&m, "y").result_type, Type::Error);
        assert_eq!(
            get_let_expr(&m, "z").result_type,
            Type::Int,
            "`.count` on an Enum receiver must type as Type::Int (receiver-agnostic)"
        );
    }

    /// `Type::Range(Box<Type>)` receiver: an unsupported member falls to the
    /// poison tail with the byte-identical generic message; `.count` stays
    /// the receiver-agnostic `Type::Int` arm.
    #[test]
    fn range_receiver_routes_to_tail_poison_and_count_arm() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
structure S {
    let r = 0mm .. 10mm
    let y = r.foo
    let z = r.count
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.message, "member access not yet supported: .foo",
            "Range receiver must fall through to the byte-identical generic \
             poison message; got: {:?}",
            err.message
        );
        assert_eq!(get_let_expr(&m, "y").result_type, Type::Error);
        assert_eq!(
            get_let_expr(&m, "z").result_type,
            Type::Int,
            "`.count` on a Range receiver must type as Type::Int (receiver-agnostic)"
        );
    }

    /// `Type::Transform(usize)` receiver (surfaced via the `Transform3` type
    /// name, task 4577): an unsupported member falls to the poison tail with
    /// the byte-identical generic message; `.count` stays the
    /// receiver-agnostic `Type::Int` arm.
    #[test]
    fn transform_receiver_routes_to_tail_poison_and_count_arm() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
structure S {
    param t : Transform3
    let y = t.foo
    let z = t.count
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.message, "member access not yet supported: .foo",
            "Transform receiver must fall through to the byte-identical \
             generic poison message; got: {:?}",
            err.message
        );
        assert_eq!(get_let_expr(&m, "y").result_type, Type::Error);
        assert_eq!(
            get_let_expr(&m, "z").result_type,
            Type::Int,
            "`.count` on a Transform receiver must type as Type::Int (receiver-agnostic)"
        );
    }

    /// `Type::Complex(Box<Type>)` receiver: an unsupported member falls to
    /// the poison tail with the byte-identical generic message; `.count`
    /// stays the receiver-agnostic `Type::Int` arm.
    #[test]
    fn complex_receiver_routes_to_tail_poison_and_count_arm() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
structure S {
    let z = complex(1.0m, 2.0m)
    let y = z.foo
    let n = z.count
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.message, "member access not yet supported: .foo",
            "Complex receiver must fall through to the byte-identical \
             generic poison message; got: {:?}",
            err.message
        );
        assert_eq!(get_let_expr(&m, "y").result_type, Type::Error);
        assert_eq!(
            get_let_expr(&m, "n").result_type,
            Type::Int,
            "`.count` on a Complex receiver must type as Type::Int (receiver-agnostic)"
        );
    }

    /// `Type::Set(Box<Type>)` receiver: an unsupported member falls to the
    /// poison tail with the byte-identical generic message; `.count` stays
    /// the receiver-agnostic `Type::Int` arm.
    #[test]
    fn set_receiver_routes_to_tail_poison_and_count_arm() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
structure S {
    param items : Set<Length>
    let y = items.foo
    let z = items.count
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.message, "member access not yet supported: .foo",
            "Set receiver must fall through to the byte-identical generic \
             poison message; got: {:?}",
            err.message
        );
        assert_eq!(get_let_expr(&m, "y").result_type, Type::Error);
        assert_eq!(
            get_let_expr(&m, "z").result_type,
            Type::Int,
            "`.count` on a Set receiver must type as Type::Int (receiver-agnostic)"
        );
    }

    /// `Type::Map(Box<Type>, Box<Type>)` receiver: `.sum` is a recognized
    /// aggregation member but Map is not List, so it must emit
    /// `DiagnosticCode::AggregationReceiverNotCollection` (anti-cascade
    /// `Type::Error`); `.count` stays the receiver-agnostic `Type::Int` arm.
    /// The Map-vs-List contrast to the happy-path List `.sum` test below.
    #[test]
    fn map_receiver_sum_is_aggregation_receiver_not_collection_count_is_int() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
structure S {
    param coll : Map<String, Length>
    let y = coll.sum
    let z = coll.count
}
"#;
        let m = compile_source(source);
        let err = the_one_error(&m.diagnostics);
        assert_eq!(
            err.code,
            Some(DiagnosticCode::AggregationReceiverNotCollection),
            "Map.sum must emit AggregationReceiverNotCollection; got: {:?}",
            err
        );
        assert_eq!(get_let_expr(&m, "y").result_type, Type::Error);
        assert_eq!(
            get_let_expr(&m, "z").result_type,
            Type::Int,
            "`.count` on a Map receiver must type as Type::Int (receiver-agnostic)"
        );
    }

    /// Happy-path aggregation contrast: a `Type::List` receiver's `.sum`
    /// resolves to the list's element type (not `Type::Error`) — pins that
    /// the aggregation dispatch inside the tail is receiver-KIND-sensitive,
    /// not just member-NAME-sensitive, from a non-Map/Map contrast.
    #[test]
    fn list_receiver_sum_resolves_to_element_type() {
        use reify_test_support::{compile_source, get_let_expr};

        let source = r#"
structure S {
    let items = [1, 2, 3]
    let y = items.sum
}
"#;
        let m = compile_source(source);
        assert!(
            m.diagnostics.is_empty(),
            "expected zero diagnostics for `items.sum` on a List<Int> receiver, got: {:?}",
            m.diagnostics
        );
        assert_eq!(
            get_let_expr(&m, "y").result_type,
            Type::Int,
            "`[1, 2, 3].sum` must resolve to the List's element type (Int), got: {:?}",
            get_let_expr(&m, "y").result_type
        );
    }

    /// The GENERAL `OverloadResolution::NoMatch` poison Error carries
    /// `DiagnosticCode::NoMatchingOverload` (`E_NO_MATCHING_OVERLOAD`), and its
    /// rendered message is byte-identical to the pre-#5476 text.
    ///
    /// A nominal (structure-typed) param called with a bare dimensioned literal
    /// is the plainest general no-match: it is not a `Selector`→`Selector` kind
    /// mismatch, so it must take the `else` branch of the NoMatch arm's code
    /// conditional. The verbatim message assertion is the mechanical form of the
    /// task's "message text unchanged" contract — a future edit that improves the
    /// wording has to come here and say so, rather than silently breaking every
    /// consumer that greps the string.
    ///
    /// PRD `docs/prds/v0_6/placeholder-type-eradication-ratchet.md` §3.3 /
    /// INV-SF-6 (task #5476).
    #[test]
    fn no_matching_overload_error_carries_no_matching_overload_code() {
        use reify_test_support::compile_source;

        let source = r#"
structure def Marker { }
pub fn takes_marker(m: Marker) -> Real { 1.0 }
structure def Probe { let x = takes_marker(5mm) }
"#;
        let compiled = compile_source(source);
        let err = the_one_error(&compiled.diagnostics);

        assert_eq!(
            err.code,
            Some(DiagnosticCode::NoMatchingOverload),
            "the general no-match poison Error must carry NoMatchingOverload, got: {:?}",
            err
        );
        assert_eq!(
            err.message,
            "no matching overload for takes_marker(Scalar[m]), \
             candidates: takes_marker(Marker) -> Real",
            "the NoMatch message text must be unchanged by the code tagging"
        );
    }

    /// Non-clobber guard for the code added above: when the no-match is
    /// specifically a wrong-kind `Selector`→`Selector` param mismatch,
    /// `coerce::is_selector_kind_mismatch_nomatch` holds and the diagnostic keeps
    /// `DiagnosticCode::SelectorKindMismatch` — it must NOT be overwritten with
    /// `NoMatchingOverload`.
    ///
    /// `edges(b)` is `Selector(Edge)`; `f`'s param is `FaceSelector` =
    /// `Selector(Face)`. Same arity, non-generic, every other param equal — the
    /// exact shape `is_selector_kind_mismatch_nomatch` looks for. This pins the
    /// task 4581 / esc-4120-17 BT1↔BT6 code-uniformity contract, which is what
    /// makes the composition path (`units.rs`) and this param-binding path report
    /// one code. GREEN before #5476 and must stay GREEN after.
    #[test]
    fn selector_kind_mismatch_nomatch_keeps_its_own_code() {
        use reify_test_support::compile_source_with_stdlib;

        let source = r#"module test.selector_kind_nomatch
pub fn takes_face(f: FaceSelector) -> Real { 1.0 }
structure def Probe {
    let b = box(10mm, 10mm, 10mm)
    let x = takes_face(edges(b))
}
"#;
        let compiled = compile_source_with_stdlib(source);
        let nomatch: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.message.starts_with("no matching overload for takes_face"))
            .collect();
        assert_eq!(
            nomatch.len(),
            1,
            "expected exactly one no-match diagnostic for takes_face, got: {:?}",
            compiled.diagnostics
        );
        assert_eq!(
            nomatch[0].code,
            Some(DiagnosticCode::SelectorKindMismatch),
            "a wrong-kind Selector→Selector no-match must KEEP SelectorKindMismatch \
             and must not be clobbered with NoMatchingOverload, got: {:?}",
            nomatch[0]
        );
    }
}

/// compiler-type-hygiene ε2: `Type`-variant MemberAccess completeness canary
/// (INV-COMP-1; PRD `docs/prds/v0_6/compiler-type-hygiene.md` §7.4, §3
/// decision 9, §8 row 11).
///
/// ε1 (decision 8) reshaped MemberAccess dispatch into one exhaustive
/// `match &compiled_obj.result_type` over all 39 `Type` variants, routing each
/// to a named `fn member_access_on_<kind>` handler or the named poison tail
/// `member_access_aggregation_or_unsupported` (the dispatch earlier in this
/// file). This canary pins that partition: `classify` below is an exhaustive
/// `match` over `TypeDiscriminants` with NO `_` arm, so adding a `Type` variant
/// fails to *compile* here until its author assigns it a MemberAccess handler
/// class — the row-11 signal (variant addition is now loud, where it used to
/// fall silently to the poison tail). The runtime assertions then pin each
/// class to the exact set of variants ε1's dispatch routes to it, so the canary
/// table cannot silently drift from the dispatch.
///
/// Landing this enforcing test flips INV-COMP-1's Status column
/// (`docs/invariants.md`) `proposed` → `enforced(type+test)` in the same commit
/// (INV-META-1): ε1 landed the `type` half (exhaustive named-tail match), ε2
/// lands the `test` half (this completeness canary).
#[cfg(test)]
mod member_access_completeness_canary {
    use reify_core::ty::TypeDiscriminants;
    use std::collections::HashSet;
    use strum::{EnumCount, IntoEnumIterator};

    /// The named MemberAccess receiver-type handler classes from the ε1 dispatch
    /// reshape. Each maps one-to-one onto a handler in this file's MemberAccess
    /// `match &compiled_obj.result_type`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum HandlerClass {
        /// `member_access_on_structure_like`
        StructureLike,
        /// `member_access_on_type_param`
        TypeParam,
        /// `member_access_on_datum`
        Datum,
        /// `member_access_on_feature`
        Feature,
        /// `member_access_aggregation_or_unsupported` — the named poison tail.
        AggregationOrUnsupportedTail,
    }

    /// Assign every `Type` discriminant to the handler class that claims it in
    /// the ε1 MemberAccess dispatch. EXHAUSTIVE, with NO `_` arm: a new `Type`
    /// variant will not compile here until it is explicitly classified — the
    /// INV-COMP-1 completeness canary (PRD §8 row 11). Keep this in lockstep
    /// with the `match &compiled_obj.result_type` dispatch in this file.
    fn classify(d: TypeDiscriminants) -> HandlerClass {
        use HandlerClass as H;
        use TypeDiscriminants as D;
        match d {
            // → member_access_on_structure_like
            D::StructureRef | D::TraitObject => H::StructureLike,
            // → member_access_on_type_param
            D::TypeParam => H::TypeParam,
            // → member_access_on_datum
            D::Axis | D::Plane | D::Frame | D::Direction | D::Point => H::Datum,
            // → member_access_on_feature
            D::Geometry | D::Selector | D::AnySelector => H::Feature,
            // → member_access_aggregation_or_unsupported (named poison tail)
            D::Bool
            | D::Int
            | D::String
            | D::Scalar
            | D::Enum
            | D::List
            | D::Set
            | D::Map
            | D::Keyed
            | D::Option
            | D::Function
            | D::Field
            | D::Feature
            | D::Vector
            | D::Tensor
            | D::Complex
            | D::Orientation
            | D::Transform
            | D::AffineMap
            | D::Range
            | D::BoundingBox
            | D::ScalarParam
            | D::Matrix
            | D::Error
            | D::Union
            | D::Relation
            | D::Applied
            | D::Projection => H::AggregationOrUnsupportedTail,
        }
    }

    /// The discriminants classified into `class`, as an order-independent set.
    fn members(class: HandlerClass) -> HashSet<TypeDiscriminants> {
        TypeDiscriminants::iter().filter(|d| classify(*d) == class).collect()
    }

    #[test]
    fn every_type_variant_is_claimed_by_exactly_one_member_access_handler_class() {
        // (a) Iteration yields every discriminant exactly once.
        let all: Vec<TypeDiscriminants> = TypeDiscriminants::iter().collect();
        assert_eq!(
            all.len(),
            TypeDiscriminants::COUNT,
            "TypeDiscriminants::iter() must yield COUNT variants",
        );

        // (b) The named special classes claim exactly the variants ε1's dispatch
        //     routes to them (set equality, order-independent). If the dispatch
        //     moves a variant between classes, update the expected set here in
        //     the same change — that is the point of the canary.
        assert_eq!(
            members(HandlerClass::StructureLike),
            HashSet::from([TypeDiscriminants::StructureRef, TypeDiscriminants::TraitObject]),
            "member_access_on_structure_like claims exactly StructureRef, TraitObject",
        );
        assert_eq!(
            members(HandlerClass::TypeParam),
            HashSet::from([TypeDiscriminants::TypeParam]),
            "member_access_on_type_param claims exactly TypeParam",
        );
        assert_eq!(
            members(HandlerClass::Datum),
            HashSet::from([
                TypeDiscriminants::Axis,
                TypeDiscriminants::Plane,
                TypeDiscriminants::Frame,
                TypeDiscriminants::Direction,
                TypeDiscriminants::Point,
            ]),
            "member_access_on_datum claims exactly Axis, Plane, Frame, Direction, Point",
        );
        assert_eq!(
            members(HandlerClass::Feature),
            HashSet::from([
                TypeDiscriminants::Geometry,
                TypeDiscriminants::Selector,
                TypeDiscriminants::AnySelector,
            ]),
            "member_access_on_feature claims exactly Geometry, Selector, AnySelector",
        );

        // (c) The named poison tail claims all remaining variants; the four
        //     special classes + the tail partition the 39 variants disjointly.
        let special = members(HandlerClass::StructureLike).len()
            + members(HandlerClass::TypeParam).len()
            + members(HandlerClass::Datum).len()
            + members(HandlerClass::Feature).len();
        let tail = members(HandlerClass::AggregationOrUnsupportedTail).len();
        assert_eq!(
            special, 11,
            "the four named special handler classes claim 11 variants",
        );
        assert_eq!(
            special + tail,
            TypeDiscriminants::COUNT,
            "the special classes + named poison tail must partition every Type discriminant",
        );
    }
}

#[cfg(test)]
mod source_order_helper_tests {
    //! task 5494: the fn-body declaration-order and pending-default helpers.
    use super::*;

    fn sig_stub(name: &str, params: &[(&str, Type)]) -> CompiledFunction {
        let params: Vec<(String, Type)> = params
            .iter()
            .map(|(n, t)| (n.to_string(), t.clone()))
            .collect();
        CompiledFunction {
            name: name.to_string(),
            doc: None,
            is_pub: false,
            param_defaults: CompiledFunction::no_defaults_for(&params),
            params,
            return_type: Type::dimensionless_scalar(),
            body: reify_ir::CompiledFnBody {
                let_bindings: Vec::new(),
                result_expr: CompiledExpr::literal(Value::Real(0.0), Type::dimensionless_scalar()),
            },
            content_hash: ContentHash::of_str(name),
            annotations: Vec::new(),
            optimized_target: None,
            type_params: Vec::new(),
        }
    }

    fn solve_real_opts() -> CompiledFunction {
        sig_stub(
            "solve",
            &[
                ("x", Type::dimensionless_scalar()),
                ("o", Type::StructureRef("Opts".to_string())),
            ],
        )
    }

    fn pending_solve() -> crate::call_table::PendingDefaults {
        let mut pending = crate::call_table::PendingDefaults::default();
        pending.insert(
            "solve",
            &solve_real_opts().params,
            HashSet::from(["o".to_string()]),
        );
        pending
    }

    fn span() -> reify_core::SourceSpan {
        reify_core::SourceSpan::new(0, 1)
    }

    #[test]
    fn pending_default_error_names_the_omitted_pending_param() {
        let pending = pending_solve();
        let mut scope = CompilationScope::new("S");
        scope.fns_with_pending_defaults = Some(&pending);
        let solve = solve_real_opts();
        let diag = pending_default_error(
            &scope,
            "solve",
            &[&solve],
            &[Type::dimensionless_scalar()],
            span(),
        )
        .expect("omitting only `o`, which is pending, is FnDefaultNotYetAvailable");
        assert_eq!(diag.code, Some(DiagnosticCode::FnDefaultNotYetAvailable));
        assert!(
            diag.message.contains("'solve'") && diag.message.contains("'o'"),
            "{}",
            diag.message
        );
    }

    #[test]
    fn pending_default_error_is_none_when_an_omitted_param_has_no_default() {
        let pending = pending_solve();
        let mut scope = CompilationScope::new("S");
        scope.fns_with_pending_defaults = Some(&pending);
        let solve = solve_real_opts();
        assert!(pending_default_error(&scope, "solve", &[&solve], &[], span()).is_none());
    }

    #[test]
    fn pending_default_error_ignores_a_same_name_overload_that_is_not_pending() {
        let pending = pending_solve();
        let mut scope = CompilationScope::new("S");
        scope.fns_with_pending_defaults = Some(&pending);
        let solve = solve_real_opts();
        let string_overload = sig_stub(
            "solve",
            &[("x", Type::String), ("o", Type::dimensionless_scalar())],
        );
        assert!(
            pending_default_error(
                &scope,
                "solve",
                &[&solve, &string_overload],
                &[Type::String],
                span()
            )
            .is_none()
        );
    }

    #[test]
    fn pending_default_error_is_none_without_a_pending_set() {
        let scope = CompilationScope::new("S");
        let solve = solve_real_opts();
        assert!(
            pending_default_error(
                &scope,
                "solve",
                &[&solve],
                &[Type::dimensionless_scalar()],
                span()
            )
            .is_none()
        );
    }

    #[test]
    fn later_declared_structure_error_fires_only_for_names_declared_later() {
        let later = HashSet::from(["Later".to_string()]);
        let mut scope = CompilationScope::new("f");
        scope.set_unavailable_local_template_names(&later);
        let diag = later_declared_structure_error(&scope, "Later", span())
            .expect("a structure declared below the fn is a declaration-order error");
        assert_eq!(
            diag.code,
            Some(DiagnosticCode::StructureDeclaredAfterFunction)
        );
        assert!(
            diag.message.contains("structure def Later"),
            "{}",
            diag.message
        );
        assert!(later_declared_structure_error(&scope, "Above", span()).is_none());
    }

    #[test]
    fn later_declared_structure_error_is_none_for_scopes_without_the_rule() {
        let scope = CompilationScope::new("S");
        assert!(later_declared_structure_error(&scope, "Later", span()).is_none());
    }
}
