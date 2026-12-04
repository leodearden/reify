//! Shared test helpers for unit-related integration test binaries.
//!
//! Include in a test binary with `mod common;` at the top of the file.
//! Helpers are `pub` so they are visible after `use common::{...}`.
//!
//! Most helpers have migrated to `reify_test_support`. This module retains:
//! - `compile_with_stdlib_helper` — delegates to `reify_test_support::compile_source_with_stdlib`
//! - `compile_errors` / `compile_errors_with_stdlib` — compile a project and return Error-severity diagnostics
//! - `assert_prelude_collision_labels` — specific to unit collision diagnostic tests
//! - `expect_scalar` / `expect_binop` — unwrap a `CompiledExpr` into its `Scalar` or `BinOp` shape
//! - `stdlib_param_si_value` / `stdlib_let_si_value` — compile a one-cell `structure def S`
//!   (typed `param` or untyped `let`) and return the cell's (si_value, dimension)
//! - `units_module` / `assert_simple_unit` — read a named unit's dimension/factor/offset from
//!   the cached `std/units` module
//! - `stdlib_build_panic_message` — the panic message of a stdlib build that must fail
//! - `assert_eq_rel` / `UNIT_EPSILON` — relative-tolerance float comparison and its default epsilon
//! - `assert_trait_constraint_binop` — assert a trait's constraint default has an expected `BinOp` shape
//! - `render` / `first_differing_line` — compare two compiles' full outputs (scenario C4)

use std::collections::BTreeMap;
use std::path::Path;

use reify_compiler::{CompiledModule, module_dag::ModuleResolver, stdlib_loader};
use reify_core::{Diagnostic, DimensionVector, Severity, SourceSpan};

/// Parse `source` and compile it with the full stdlib prelude seeded into the
/// unit registry.  Panics if the parser returns any errors.
///
/// Delegates to [`reify_test_support::compile_source_with_stdlib`]; kept as a
/// thin wrapper so that `imperial_units_tests.rs` (outside this task's scope)
/// can continue importing via `mod common`.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn compile_with_stdlib_helper(source: &str) -> reify_compiler::CompiledModule {
    reify_test_support::compile_source_with_stdlib(source)
}

/// Compile the named entry file within `dir` using `stdlib` as the stdlib root
/// and return the Error-severity diagnostics from the last (entry) module.
///
/// This is the flexible variant used when the test needs a custom stdlib
/// directory (e.g. one built inside the test's temp dir).  Panics if
/// `compile_project` returns `Err` or yields no modules.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn compile_errors_with_stdlib(dir: &Path, entry: &str, stdlib: &Path) -> Vec<Diagnostic> {
    let resolver = ModuleResolver::new(dir, stdlib);
    let result = reify_compiler::module_dag::compile_project(&dir.join(entry), &resolver);
    let modules = result.expect("compile_project should return Ok even with diagnostics");
    let last = modules.into_iter().last().expect("no modules returned");
    last.diagnostics
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

/// Compile the named entry file within `dir` using `dir/stdlib` as the stdlib
/// root and return the Error-severity diagnostics from the last (entry) module.
///
/// Delegates to [`compile_errors_with_stdlib`] with the conventional default
/// stdlib path `dir.join("stdlib")`.  Panics if `compile_project` returns
/// `Err` or yields no modules.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn compile_errors(dir: &Path, entry: &str) -> Vec<Diagnostic> {
    compile_errors_with_stdlib(dir, entry, &dir.join("stdlib"))
}

/// Assert that `diag` emits exactly two labels with the prelude-collision shape:
/// - `labels[0]`: user's in-file duplicate decl (span is not empty and not
///   `SourceSpan::empty(0)`)
/// - `labels[1]`: prelude sentinel (`span.is_prelude()`) with a message that
///   contains "prelude" to convey provenance
///
/// Used by cross-module user unit collision diagnostics in `module_dag_tests`,
/// `unit_registry_tests`, and `user_defined_unit_tests`.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn assert_prelude_collision_labels(diag: &Diagnostic) {
    assert_eq!(
        diag.labels.len(),
        2,
        "diagnostic should emit exactly two labels (user dup + prelude sentinel), got {:?}",
        diag.labels
    );
    let empty_span = SourceSpan::empty(0);
    assert_ne!(
        diag.labels[0].span, empty_span,
        "first label '{}' must not be SourceSpan::empty(0)",
        diag.labels[0].message
    );
    assert!(
        diag.labels[1].span.is_prelude(),
        "second label '{}' must have is_prelude() span, got {:?}",
        diag.labels[1].message,
        diag.labels[1].span
    );
    assert!(
        diag.labels[1].message.contains("prelude"),
        "second label message must contain 'prelude', got: {:?}",
        diag.labels[1].message
    );
}

/// Standard tolerance for unit SI-value assertions across the test suite.
///
/// All unit SI-value comparisons (e.g. `10mm → 0.01 m`) use this epsilon.
/// A tighter tolerance (e.g. 1e-10) is unnecessary and risks spurious failures
/// on platforms with slightly different FP rounding.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub const UNIT_EPSILON: f64 = 1e-9;

/// Extract a `(si_value, dimension)` pair from a `Scalar` literal expression.
///
/// Panics with a descriptive message if `expr` is not a
/// `CompiledExprKind::Literal(Value::Scalar { .. })`.  Use this instead of
/// the three-level `if let` / `else panic!` pattern that previously appeared
/// at every scalar-assertion site.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn expect_scalar(expr: &reify_ir::CompiledExpr) -> (f64, reify_core::DimensionVector) {
    match &expr.kind {
        reify_ir::CompiledExprKind::Literal(reify_ir::Value::Scalar {
            si_value,
            dimension,
        }) => (*si_value, *dimension),
        other => panic!(
            "expected CompiledExprKind::Literal(Value::Scalar {{ .. }}), got {:?}",
            other
        ),
    }
}

/// Return the compiled `std/units` module from the cached stdlib.
///
/// Uses the `OnceLock`-backed `load_stdlib()` so repeated calls are free.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn units_module() -> &'static CompiledModule {
    stdlib_loader::load_stdlib()
        .iter()
        .find(|m| format!("{}", m.path) == "std/units")
        .expect("std/units module not found")
}

/// Drive the production stdlib build, `stdlib_loader::build_stdlib_modules`,
/// on `sources` and return its panic message.
///
/// Panics (failing the test) if the build did NOT panic, or if the payload is
/// neither `String` nor `&'static str`. Callers assert on the message CONTENT,
/// so an unrelated build failure cannot satisfy them.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
#[track_caller]
pub fn stdlib_build_panic_message(sources: &[(&str, &str)]) -> String {
    reify_test_support::panic_message_of(|| {
        stdlib_loader::build_stdlib_modules(sources);
    })
}

/// Assert `a ≈ b` within `max(|a|, |b|) * rel_tol`.
///
/// Uses the larger magnitude as the scale so the tolerance is robust when one
/// operand is zero. When both operands are zero, the scale is zero too — falls
/// back to `rel_tol` as an absolute tolerance so the comparison still
/// distinguishes 0 from a tiny non-zero value rather than producing `tol = 0`
/// (which would falsely fail on bit-equal zeros under `<`).
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn assert_eq_rel(a: f64, b: f64, rel_tol: f64, msg: &str) {
    let scale = a.abs().max(b.abs());
    let tol = if scale == 0.0 {
        rel_tol
    } else {
        scale * rel_tol
    };
    assert!(
        (a - b).abs() < tol,
        "{}: expected {} ≈ {} (tol {})",
        msg,
        a,
        b,
        tol
    );
}

/// Assert that a named unit in `std/units` has the expected dimension, factor
/// (within `rel_tol` relative tolerance), and no offset.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn assert_simple_unit(
    name: &str,
    expected_dim: DimensionVector,
    expected_factor: f64,
    rel_tol: f64,
) {
    let module = units_module();
    let u = module
        .units
        .iter()
        .find(|u| u.name == name)
        .unwrap_or_else(|| panic!("unit '{}' not found in std/units", name));
    assert_eq!(u.dimension, expected_dim, "unit '{}' dimension wrong", name);
    assert_eq_rel(
        u.factor,
        expected_factor,
        rel_tol,
        &format!("unit '{}' factor", name),
    );
    assert!(u.offset.is_none(), "unit '{}' should have no offset", name);
}

/// Compile a structure with a single default-valued param and return the
/// Scalar's (si_value, dimension) from its default expression.
///
/// Source compiled: `structure def S { param x : <param_type> = <literal> }`
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
#[track_caller]
pub fn stdlib_param_si_value(param_type: &str, literal: &str) -> (f64, DimensionVector) {
    let source = format!(
        "structure def S {{ param x : {} = {} }}",
        param_type, literal
    );
    single_cell_si_value(&source, compile_with_stdlib_helper, "x")
}

/// Compile a structure with a single untyped-`let` binding and return the
/// value cell's (si_value, dimension) from its default expression.
///
/// Source compiled: `structure def S { let x = <quantity> }`
///
/// Uses `compile_source_with_stdlib_allow_parse_errors` rather than the plain
/// `compile_source_with_stdlib` helper, which panics on a parse error before
/// this function's own error assertion can report which probe was bad.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
#[track_caller]
pub fn stdlib_let_si_value(quantity: &str) -> (f64, DimensionVector) {
    let source = format!("structure def S {{ let x = {quantity} }}");
    single_cell_si_value(
        &source,
        reify_test_support::compile_source_with_stdlib_allow_parse_errors,
        "x",
    )
}

/// Shared core of [`stdlib_param_si_value`] and [`stdlib_let_si_value`]:
/// compiles `source` via `compile`, asserts a clean compile, and returns
/// `member`'s `(si_value, dimension)` from its default expression in the `S`
/// template.
///
/// Takes `compile` rather than an already-compiled module so `source` and the
/// module it produces cannot drift apart — the two callers differ only in
/// the source template they format and the compile helper they invoke; this
/// is everything after that.
#[track_caller]
fn single_cell_si_value(
    source: &str,
    compile: impl FnOnce(&str) -> CompiledModule,
    member: &str,
) -> (f64, DimensionVector) {
    let module = compile(source);
    let errs = reify_test_support::errors_only(&module);
    assert!(
        errs.is_empty(),
        "source `{source}` produced errors: {errs:?}"
    );
    expect_scalar(reify_test_support::get_let_expr_in(&module, "S", member))
}

/// Extract an `(op, left, right)` triple from a `BinOp` expression.
///
/// Panics with a descriptive message if `expr` is not a
/// `CompiledExprKind::BinOp { .. }`.  Use this instead of the nested
/// `if let` / `else panic!` pattern that previously appeared at every
/// BinOp-assertion site.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn expect_binop(
    expr: &reify_ir::CompiledExpr,
) -> (
    &reify_ir::BinOp,
    &reify_ir::CompiledExpr,
    &reify_ir::CompiledExpr,
) {
    match &expr.kind {
        reify_ir::CompiledExprKind::BinOp { op, left, right } => (op, left, right),
        other => panic!("expected CompiledExprKind::BinOp {{ .. }}, got {:?}", other),
    }
}

/// Assert that `trait_def` has a `DefaultKind::Constraint` whose expression is
/// `BinOp { op: expected_op, left: Ident(expected_member), right: NumberLiteral(rhs) }`
/// where `|rhs - expected_rhs| <= rhs_epsilon`.
///
/// This tightens the constraint-present check: a regression that flips the
/// operator or changes the bound will fail here.  Shape is:
///   `BinOp { op: expected_op, left: Ident(expected_member), right: NumberLiteral(rhs) }`
/// with `|rhs - expected_rhs| <= rhs_epsilon`.
#[track_caller]
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn assert_trait_constraint_binop(
    trait_def: &reify_compiler::CompiledTrait,
    trait_name: &str,
    expected_member: &str,
    expected_op: &str,
    expected_rhs: f64,
    rhs_epsilon: f64,
) {
    use reify_ast::ExprKind;
    use reify_compiler::DefaultKind;

    let constraint_default = trait_def
        .defaults
        .iter()
        .find(|d| {
            if let DefaultKind::Constraint(decl) = &d.kind {
                matches!(&decl.expr.kind, ExprKind::BinOp { left, .. }
                    if matches!(&left.kind, ExprKind::Ident(n) if n == expected_member))
            } else {
                false
            }
        })
        .unwrap_or_else(|| {
            panic!(
                "{} must have a constraint default on '{}', got defaults: {:?}",
                trait_name,
                expected_member,
                trait_def
                    .defaults
                    .iter()
                    .map(|d| format!("{:?}", d.kind))
                    .collect::<Vec<_>>()
            )
        });

    let DefaultKind::Constraint(decl) = &constraint_default.kind else {
        unreachable!(
            "{} default for '{}' matched the Constraint predicate but kind is not Constraint",
            trait_name, expected_member
        )
    };
    let ExprKind::BinOp { op, left: _, right } = &decl.expr.kind else {
        unreachable!(
            "{} constraint expr for '{}' is not a BinOp, got {:?}",
            trait_name, expected_member, decl.expr.kind
        )
    };
    assert_eq!(
        op.as_str(),
        expected_op,
        "{} constraint op for '{}' should be '{}', got '{}'",
        trait_name,
        expected_member,
        expected_op,
        op
    );
    // The numeric coefficient may be wrapped in a dimensioned-multiply chain
    // such as `0.0 * 1N / 1m` (esc-3115-112: trait constraints comparing a
    // dimensioned LHS to a bare-numeric RHS evaluate to Indeterminate at
    // runtime, so stdlib RHS literals are dimensioned). The shape parses as
    // `((coefficient * unit_a) * unit_b)` (or with a `/` instead of `*`); walk
    // the left spine of any `*`/`/` BinOp until we find the NumberLiteral.
    //
    // After task ζ migrated the stdlib electrical bounds to compound unit
    // literals (`0.0001ohm*m`), the RHS may instead be a single
    // `ExprKind::QuantityLiteral { value, .. }`. Its `value` field is the same
    // coefficient the BinOp spine-walk would extract — the migrated bounds use
    // SI-factor-1 units (ohm, m), so the coefficient equals the SI value — so
    // it is accepted via the same `break <coefficient>` path.
    //
    // Coverage note (deliberate): this helper verifies only the operator and
    // the numeric coefficient — NOT that the RHS is dimensioned. That means a
    // regression dropping the unit chain (e.g. back to bare `resistivity <
    // 0.0001`) would still pass trait-def-level callers here. The
    // dimensioned-RHS contract from esc-3115-112 is intentionally pinned at the
    // template-injection level instead (the Copper/Glass `result_type ==
    // Scalar { dimension: … }` assertions in materials_electrical_tests.rs),
    // which catches the propagated regression end-to-end. Keeping this helper
    // shape-only avoids re-deriving expected dimensions at every trait-def call
    // site; the gap is a documented, deliberate choice, not silent erosion.
    let coefficient_value = {
        let mut cursor = right.as_ref();
        loop {
            match &cursor.kind {
                ExprKind::NumberLiteral { value: v, .. } => break *v,
                // Compound unit literal (`0.0001ohm*m`, task ζ): the whole
                // dimensioned RHS folds to a single QuantityLiteral whose
                // `value` is the leading coefficient. This helper compares
                // COEFFICIENTS, not resolved SI values (mirroring the
                // NumberLiteral path above); the two coincide here only
                // because every current caller's unit has SI factor 1 (ohm,
                // m). Foot-gun for a future caller: a scaled unit such as
                // `1mm` or `1MPa` yields coefficient 1, NOT its SI magnitude
                // (1e-3, 1e6), so pass `expected_rhs` as the coefficient, not
                // the SI value, or this assertion will spuriously mismatch.
                ExprKind::QuantityLiteral { value, .. } => break *value,
                ExprKind::BinOp { op, left, .. } if op.as_str() == "*" || op.as_str() == "/" => {
                    cursor = left;
                }
                other => panic!(
                    "{} constraint RHS for '{}' should be a NumberLiteral, a \
                     compound QuantityLiteral, or a dimensioned-multiply chain \
                     rooted at a NumberLiteral, got {:?}",
                    trait_name, expected_member, other
                ),
            }
        }
    };
    assert!(
        (coefficient_value - expected_rhs).abs() <= rhs_epsilon,
        "{} constraint RHS coefficient for '{}' should be {} (±{}), got {}",
        trait_name,
        expected_member,
        expected_rhs,
        rhs_epsilon,
        coefficient_value
    );
}

/// The module's full `Debug` render, with each template's two unordered
/// collections moved into ordered ones so two compiles render alike.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn render(module: &CompiledModule) -> String {
    let mut module = module.clone();
    let ordered: Vec<_> = module
        .templates
        .iter_mut()
        .map(|template| {
            let mut controlling: Vec<_> = std::mem::take(&mut template.structure_controlling)
                .into_iter()
                .collect();
            controlling.sort();
            let meta: BTreeMap<_, _> = std::mem::take(&mut template.meta).into_iter().collect();
            (template.name.clone(), controlling, meta)
        })
        .collect();
    format!("{module:#?}\n{ordered:#?}")
}

/// The first line at which two renders differ, as `(line number, kept,
/// cleared)`. A render that has already ended shows `None` on that side, so a
/// difference in length alone still names the first extra line.
#[allow(dead_code)] // used by some, but not all, test binaries that include this module
pub fn first_differing_line<'a>(
    kept: &'a str,
    cleared: &'a str,
) -> Option<(usize, Option<&'a str>, Option<&'a str>)> {
    let (mut kept, mut cleared) = (kept.lines(), cleared.lines());
    (1..)
        .map(|number| (number, kept.next(), cleared.next()))
        .take_while(|(_, kept, cleared)| kept.is_some() || cleared.is_some())
        .find(|(_, kept, cleared)| kept != cleared)
}
