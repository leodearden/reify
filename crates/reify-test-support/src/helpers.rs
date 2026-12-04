//! Shared test helpers.
//!
//! Helpers that need an evaluation engine are gated behind the
//! `eval-helpers` feature. The rest are un-gated: compiling source, filtering
//! and asserting on diagnostics, and inspecting compiled output.

use reify_compiler::TopologyTemplate;
#[cfg(feature = "eval-helpers")]
use reify_core::{Diagnostic, Severity};
use reify_ir::{CompiledExpr, CompiledExprKind, CompiledFunction};

#[cfg(feature = "eval-helpers")]
use crate::compile::{parse_and_compile, parse_and_compile_with_stdlib};
#[cfg(feature = "eval-helpers")]
use crate::diagnostics::{assert_no_error_diagnostics, collect_errors};
#[cfg(feature = "eval-helpers")]
use crate::mocks::{MockConstraintChecker, MockGeometryKernel};

/// Collect all `ValueRef` member names reachable from `expr`.
///
/// This is the canonical, walk-backed replacement for the per-file
/// `collect_value_ref_members` copies that existed in the compiler test suite.
/// Unlike those hand-rolled copies (which matched only `ValueRef`, `BinOp`, and
/// `UnOp`, dropping refs under any other variant via `_ => vec![]`), this
/// implementation is backed by [`CompiledExpr::walk`], which performs an
/// exhaustive pre-order traversal of **every** [`CompiledExprKind`] variant.
/// This means `ValueRef` nodes nested under `FunctionCall`, `Conditional`,
/// `OptionSome`, `ListLiteral`, etc. are now correctly collected (item-#3 fix).
/// When a new `CompiledExprKind` variant is added, `walk`'s exhaustive match
/// forces an update there, and this helper benefits automatically.
///
/// Returns owned `String`s (not `&str`s) because `walk`'s closure parameter
/// has a higher-ranked lifetime — a borrow of `cell_id.member` cannot escape
/// into a `Vec<&str>` tied to `expr`'s lifetime.
pub fn collect_value_ref_members(expr: &CompiledExpr) -> Vec<String> {
    let mut members = Vec::new();
    expr.walk(&mut |e| {
        if let CompiledExprKind::ValueRef(cell_id) = &e.kind {
            members.push(cell_id.member.clone());
        }
    });
    members
}

/// Create a new `Engine` backed by a fresh `MockConstraintChecker` and no
/// geometry kernel. Suitable for tests that only need to evaluate logic
/// expressions and constraints without real geometry. Solver-free by contract.
#[cfg(feature = "eval-helpers")]
pub fn make_engine() -> reify_eval::Engine {
    let checker = MockConstraintChecker::new();
    reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(checker), None)
}

/// Create a new `Engine` backed by the real `SimpleConstraintChecker` and no
/// geometry kernel. Suitable for integration tests that need the real
/// constraint semantics (Satisfied/Violated/Indeterminate) rather than the
/// mock's tracking-only stub. Solver-free by contract.
#[cfg(feature = "eval-helpers")]
pub fn make_simple_engine() -> reify_eval::Engine {
    reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(reify_constraints::SimpleConstraintChecker), None)
}

/// Create a new `Engine` backed by a fresh `MockConstraintChecker` and a fresh
/// `MockGeometryKernel` — [`make_engine`] plus a mock kernel. Suitable for
/// structural surfacing tests; the mock's `tessellate` returns a canned mesh,
/// so it pins surface shape but cannot validate placement. Construct the
/// engine inline instead when a test needs the kernel's `operations_ref()`,
/// since this factory moves the kernel into the engine. Solver-free by contract.
#[cfg(feature = "eval-helpers")]
pub fn make_engine_with_mock_kernel() -> reify_eval::Engine {
    reify_eval::Engine::new(
        reify_eval::SolverPosture::SolverFree,
        Box::new(MockConstraintChecker::new()),
        Some(Box::new(MockGeometryKernel::new())),
    )
}

/// Parse, compile (asserting no errors), and evaluate `source` using a
/// `MockConstraintChecker` engine. Returns the `EvalResult`.
///
/// Convenience pipeline for eval tests that need value evaluation without
/// real constraint semantics.
///
/// # Panics
/// Panics on parse errors, compile errors, or eval-phase diagnostics.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn eval_source(source: &str) -> reify_eval::EvalResult {
    let compiled = parse_and_compile(source);
    let mut engine = make_engine();
    let result = engine.eval(&compiled);
    let eval_errors = collect_errors(&result.diagnostics);
    assert!(
        eval_errors.is_empty(),
        "eval-phase errors: {:?}",
        eval_errors
    );
    result
}

/// Parse, compile (asserting no errors), and check `source` using a
/// `SimpleConstraintChecker` engine. Returns the `CheckResult`.
///
/// Convenience pipeline for tests that need real constraint satisfaction
/// semantics (Satisfied/Violated/Indeterminate).
///
/// # Panics
/// Panics on parse errors or compile errors.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn check_source(source: &str) -> reify_eval::CheckResult {
    let compiled = parse_and_compile(source);
    let mut engine = make_simple_engine();
    engine.check(&compiled)
}

/// Parse, compile with stdlib (asserting no errors), and check `source`
/// using a `SimpleConstraintChecker` engine. Returns the `CheckResult`.
///
/// Like [`check_source`] but uses `parse_and_compile_with_stdlib` so that
/// stdlib types and traits are available during compilation.
///
/// # Panics
/// Panics on parse errors or compile errors.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn check_source_with_stdlib(source: &str) -> reify_eval::CheckResult {
    let compiled = parse_and_compile_with_stdlib(source);
    let mut engine = make_simple_engine();
    engine.check(&compiled)
}

/// Assert that an [`reify_eval::EvalResult`] contains no Error-severity
/// diagnostics. Panics with diagnostic details if any errors are found.
///
/// # Panics
/// Panics if `result.diagnostics` contains any [`reify_types::Severity::Error`]
/// entry. The panic message lists all error diagnostics for easy debugging.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn assert_no_eval_errors(result: &reify_eval::EvalResult) {
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "eval errors: {:?}", errors);
}

/// Assert that a [`reify_eval::CheckResult`] contains no Error-severity diagnostics.
///
/// Use this immediately after `engine.check(&compiled)` — before inspecting
/// `constraint_results` or `values` — so that eval-phase errors produce a precise
/// failure message rather than an opaque `unwrap()`/index-out-of-bounds panic.
///
/// # Panics
/// Panics if `result.diagnostics` contains any [`reify_types::Severity::Error`]
/// entry. The panic message lists all error diagnostics for easy debugging.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn assert_no_check_errors(result: &reify_eval::CheckResult) {
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "check errors: {:?}", errors);
}

/// Assert that an [`reify_eval::EvalResult`] contains no diagnostics of any severity.
///
/// This is stricter than [`assert_no_eval_errors`]: it also fails on Warning, Info,
/// and any other severity. Use this when the expected outcome is completely clean — no
/// errors, no warnings, no informational messages. This is appropriate for tests
/// verifying simple, well-formed inputs where any diagnostic indicates a regression.
///
/// # Panics
/// Panics if `result.diagnostics` is non-empty. The panic message lists all diagnostics.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn assert_eval_clean(result: &reify_eval::EvalResult) {
    assert!(
        result.diagnostics.is_empty(),
        "expected no diagnostics, got: {:?}",
        result.diagnostics
    );
}

/// Run a full geometry pipeline for a given [`reify_compiler::ModifyKind`].
///
/// Creates a module with 2 compiled ops:
///
/// - Op 0: `Box` primitive at 20 mm × 20 mm × 20 mm
/// - Op 1: `Modify` with `kind`, `target: GeomRef::Step(0)`, and `modify_args`
///
/// Runs the `Engine` with a fresh `MockConstraintChecker` and `MockGeometryKernel`,
/// then asserts:
///
/// - No error diagnostics were produced
/// - `result.geometry_output` is `Some` (geometry was emitted)
///
/// Returns the [`reify_eval::BuildResult`] and the recorded
/// [`crate::mocks::GeometryOpRecord`]s as owned values.
///
/// # Example
///
/// ```ignore
/// let (result, ops) = run_modify_pipeline(
///     ModifyKind::Chamfer,
///     vec![("distance".into(), CompiledExpr::literal(mm(3.0), Type::length()))],
/// );
/// assert_eq!(ops.len(), 2);
/// assert!(matches!(ops[1].op, GeometryOp::Chamfer { .. }));
/// ```
///
/// # Panics
///
/// Panics if the build produces error diagnostics or no geometry output.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn run_modify_pipeline(
    kind: reify_compiler::ModifyKind,
    modify_args: Vec<(String, reify_ir::CompiledExpr)>,
) -> (reify_eval::BuildResult, Vec<crate::mocks::GeometryOpRecord>) {
    use reify_compiler::{CompiledGeometryOp, GeomRef, PrimitiveKind};
    use reify_core::Type;
    use reify_ir::ExportFormat;

    let mm_literal =
        |v: f64| reify_ir::CompiledExpr::literal(crate::values::mm(v), Type::length());

    let entity_name = format!("Test{kind:?}");

    let box_op = CompiledGeometryOp::Primitive {
        kind: PrimitiveKind::Box,
        args: vec![
            ("size_x".into(), mm_literal(20.0)),
            ("size_y".into(), mm_literal(20.0)),
            ("size_z".into(), mm_literal(20.0)),
        ],
    };

    let modify_op = CompiledGeometryOp::Modify {
        kind,
        target: GeomRef::Step(0),
        args: modify_args,
    };

    let template = crate::builders::TopologyTemplateBuilder::new(&entity_name)
        .realization(&entity_name, 0, vec![box_op, modify_op])
        .build();

    let module = crate::builders::CompiledModuleBuilder::new(reify_core::ModulePath::single(
        format!("test_{}", entity_name.to_lowercase()),
    ))
    .template(template)
    .build();

    let checker = MockConstraintChecker::new();
    let kernel = MockGeometryKernel::new();
    let ops_ref = kernel.operations_ref();

    let mut engine = reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(checker), Some(Box::new(kernel)));
    let result = engine.build(&module, ExportFormat::Step);

    assert_no_error_diagnostics(&result.diagnostics, "run_modify_pipeline");
    assert!(
        result.geometry_output.is_some(),
        "engine should produce geometry output"
    );

    let ops = ops_ref.lock().unwrap().clone();
    (result, ops)
}

/// Build `compiled` against a fresh [`MockGeometryKernel`] as
/// `ExportFormat::Step`, returning the EVAL-layer `BuildResult.diagnostics`
/// — never the incoming compile-layer ones — and every
/// [`reify_ir::GeometryOp`] that reached the kernel.
///
/// Those two slots are deliberately NARROWER than [`run_modify_pipeline`]'s
/// `(BuildResult, Vec<GeometryOpRecord>)`: neither `geometry_output` nor a
/// record's result handle answers a question a units-gate e2e asks.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn build_against_mock_kernel(
    compiled: reify_compiler::CompiledModule,
) -> (Vec<Diagnostic>, Vec<reify_ir::GeometryOp>) {
    let kernel = MockGeometryKernel::new();
    let ops_ref = kernel.operations_ref();
    let mut engine = reify_eval::Engine::new(
        reify_eval::SolverPosture::SolverFree,
        Box::new(MockConstraintChecker::new()),
        Some(Box::new(kernel)),
    );
    let result: reify_eval::BuildResult = engine.build(&compiled, reify_ir::ExportFormat::Step);
    let ops = ops_ref
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.op.clone())
        .collect();
    (result.diagnostics, ops)
}

/// Retrieve the `ValueCellDecl` of a value cell by name from a named template.
///
/// Resolves any value cell — `let` bindings and `param`s (defaulted or `auto`) alike —
/// since lookup keys on the cell's member name, not its kind.
///
/// Returns the full declaration (kind, visibility, is_aux, cell_type,
/// default_expr, ...) rather than just the compiled default expression.
/// Callers needing only the compiled default expression should prefer
/// [`get_let_expr_in`], which delegates here.
///
/// Takes a `&CompiledModule` plus a template name; [`get_value_cell_in_template`] is
/// the sibling for a `&TopologyTemplate` the caller already holds.
///
/// Resolves through [`try_get_value_cell_in_template`]; see its rustdoc for the
/// resolution contract.
///
/// # Panics
/// - `"no template named '{template_name}'"` if no template with that name exists.
/// - `"no value cell named '{cell_name}' in template '{template_name}'; has: [...]"` if the
///   cell is absent — the panic lists the `entity.member` of every cell the template does carry.
/// - `"ambiguous cell name '{cell_name}' in template '{template_name}'"` if the member is
///   ambiguous (raised by [`try_get_value_cell_in_template`]), naming the colliding entities.
#[track_caller]
pub fn get_value_cell_in<'a>(
    module: &'a reify_compiler::CompiledModule,
    template_name: &str,
    cell_name: &str,
) -> &'a reify_compiler::ValueCellDecl {
    let Some(template) = module.templates.iter().find(|t| t.name == template_name) else {
        panic!("no template named '{template_name}'")
    };
    get_value_cell_in_template(template, cell_name)
}

/// Retrieve a value cell declaration by name from a template you already hold.
///
/// Reach for this when you hold a `&TopologyTemplate` directly — e.g. from
/// [`compile_first_template`] or [`compile_template`], both of which return an *owned*
/// `TopologyTemplate` and consume the compiled module in the process, so they cannot feed
/// [`get_value_cell_in`] (which takes a `&CompiledModule` plus a template name).
/// [`get_let_expr_in_template`] is the expr-only sibling: it yields the cell's
/// `default_expr` rather than the declaration, so it panics on a defaultless cell
/// where this function returns that cell as-is. [`try_get_value_cell_in_template`] is the
/// tolerant variant, for callers to which absence is an expected outcome.
/// [`get_value_cell`] is the module-level wrapper for a module's first template.
///
/// Resolves through [`try_get_value_cell_in_template`]; see its rustdoc for the
/// resolution contract.
///
/// # Panics
/// - `"no value cell named '{cell_name}' in template '{template.name}'; has: [...]"` if the
///   cell is absent — the panic lists the `entity.member` of every cell the template does carry.
/// - `"ambiguous cell name '{cell_name}' in template '{template.name}'"` if the member is
///   ambiguous (raised by [`try_get_value_cell_in_template`]).
#[track_caller]
pub fn get_value_cell_in_template<'a>(
    template: &'a TopologyTemplate,
    cell_name: &str,
) -> &'a reify_compiler::ValueCellDecl {
    // let-else, not a closure: see tests/track_caller_panic_location.rs
    let Some(cell) = try_get_value_cell_in_template(template, cell_name) else {
        let available: Vec<String> = template
            .value_cells
            .iter()
            .map(|vc| vc.id.to_string())
            .collect();
        panic!(
            "no value cell named '{cell_name}' in template '{}'; has: {available:?}",
            template.name
        )
    };
    cell
}

/// Resolve a value cell by name from a template you already hold, tolerating absence.
///
/// THE single ambiguity-guarded cell walk: every value-cell entry point in this module
/// resolves through it, so the resolution contract is stated here and only here.
///
/// Resolution keys on `id.member`:
/// - A sole match is returned whatever its `id.entity`, a scoped sub/connect
///   cell such as `Manifold.v.area` included: the own-cell preference below
///   only breaks ties.
/// - When several cells share the member under different entities, the
///   template's own cell (`id.entity` equal to the template's name) wins,
///   matching how `.ri` source names the member inside that template: the
///   scoped override in `sub v : Vent { area = auto }` is `v.area`, so a parent
///   `let area = ...` beside it resolves to the parent's own cell.
/// - A tie the own cell cannot break panics naming the colliding entities
///   (see # Panics): no colliding cell is the template's own, or more than one
///   is. The realistic producer is two scoped sub/connect overrides of one
///   member with no same-named parent cell — `sub v : Vent { area = auto }`
///   beside `sub w : Vent { area = auto }` — and scoped cells are always
///   defaultless `Auto` cells (`id.entity = "Parent.sub"`, `default_expr: None`).
///
/// If a specific entity's cell matters, disambiguate before calling, e.g. by
/// searching `template.value_cells` directly for the desired full id
/// (`vc.id == ValueCellId::new(entity, member)`).
///
/// `None` means the member is ABSENT, and only that — an unresolvable collision still
/// panics rather than collapsing into `None`, so a caller checking absence can never read
/// "no such cell" when the truth is "several cells matched and none won". Reach for this
/// variant when absence is an expected outcome (asserting a cell is *not* declared); use
/// [`get_value_cell_in_template`] when absence is a test failure.
///
/// # Panics
/// - `"ambiguous cell name '{cell_name}' in template '{template.name}'"` if the collision is
///   ambiguous — no colliding cell is the template's own, or more than one is — naming the
///   colliding `id.entity` values.
#[track_caller]
pub fn try_get_value_cell_in_template<'a>(
    template: &'a TopologyTemplate,
    cell_name: &str,
) -> Option<&'a reify_compiler::ValueCellDecl> {
    let matching: Vec<_> = template
        .value_cells
        .iter()
        .filter(|vc| vc.id.member == cell_name)
        .collect();
    match matching.as_slice() {
        [] => None,
        [only] => Some(only),
        many => Some(resolve_member_collision(template, cell_name, many)),
    }
}

/// Resolves a member collision among `colliding` (every cell of `template` sharing
/// `cell_name`) to the template's own cell: the one whose `id.entity` is the template's name.
///
/// # Panics
/// - `"ambiguous cell name '{cell_name}' in template '{template.name}'"` if the collision stays
///   ambiguous (see [`try_get_value_cell_in_template`]), naming the colliding `id.entity` values.
#[track_caller]
fn resolve_member_collision<'a>(
    template: &'a TopologyTemplate,
    cell_name: &str,
    colliding: &[&'a reify_compiler::ValueCellDecl],
) -> &'a reify_compiler::ValueCellDecl {
    let own: Vec<_> = colliding
        .iter()
        .copied()
        .filter(|vc| vc.id.entity == template.name)
        .collect();
    match own.as_slice() {
        [only_own] => only_own,
        _ => {
            let template_name = &template.name;
            let colliding_count = colliding.len();
            let entities: Vec<&str> = colliding.iter().map(|vc| vc.id.entity.as_str()).collect();
            panic!(
                "ambiguous cell name '{cell_name}' in template '{template_name}': \
                 {colliding_count} value cells share this member, under entities {entities:?}; \
                 the template's own entity '{template_name}' does not single one out, so \
                 disambiguate by searching `template.value_cells` for the desired full id \
                 (`vc.id == ValueCellId::new(entity, member)`)"
            )
        }
    }
}

/// THE single site of "has no default expr", shared by [`get_let_expr_in`] and
/// [`get_let_expr_in_template`].
///
/// # Panics
/// - `"value cell '{cell.id.member}' in '{template_name}' has no default expr"` if
///   `default_expr` is `None`.
#[track_caller]
fn require_default_expr<'a>(
    cell: &'a reify_compiler::ValueCellDecl,
    template_name: &str,
) -> &'a CompiledExpr {
    let Some(expr) = cell.default_expr.as_ref() else {
        let cell_name = &cell.id.member;
        panic!("value cell '{cell_name}' in '{template_name}' has no default expr")
    };
    expr
}

/// Retrieve the compiled `default_expr` of any value cell by name from a template you already hold.
///
/// Resolves any value cell carrying a `default_expr` — `let` bindings and defaulted
/// `param`s alike — since lookup keys on the cell's member name, not its kind. A
/// defaultless cell (e.g. an `auto` param) panics; see # Panics.
///
/// Reach for this when you're already holding a `&TopologyTemplate` directly — e.g. from
/// [`compile_first_template`] or [`compile_template`], both of which return an *owned*
/// `TopologyTemplate` and consume the compiled module in the process, so they cannot feed
/// [`get_let_expr_in`]/[`get_let_expr`] (which both take `&CompiledModule`).
///
/// Resolves through [`try_get_value_cell_in_template`]; see its rustdoc for the
/// resolution contract.
///
/// # Panics
/// - `"no value cell named '{cell_name}' in template '{template.name}'; has: [...]"` if the
///   cell is absent — the panic lists the `entity.member` of every cell the template does carry.
/// - `"ambiguous cell name '{cell_name}' in template '{template.name}'"` if the member is
///   ambiguous (raised by [`try_get_value_cell_in_template`]).
/// - `"value cell '{cell_name}' in '{template.name}' has no default expr"` if `default_expr` is `None`.
#[track_caller]
pub fn get_let_expr_in_template<'a>(
    template: &'a TopologyTemplate,
    cell_name: &str,
) -> &'a CompiledExpr {
    require_default_expr(
        get_value_cell_in_template(template, cell_name),
        &template.name,
    )
}

/// Retrieve the compiled `default_expr` of any value cell by name from a named template.
///
/// Variant of [`get_let_expr`] for multi-structure modules where `templates.first()` may
/// not be the desired template.
///
/// Delegates to [`get_value_cell_in`] for template and cell resolution.
///
/// # Panics
/// - `"no template named '{template_name}'"` if no template with that name exists (raised by
///   [`get_value_cell_in`]).
/// - `"no value cell named '{cell_name}' in template '{template_name}'; has: [...]"` if the cell
///   is absent (raised by [`get_value_cell_in`]).
/// - `"ambiguous cell name '{cell_name}' in template '{template_name}'"` if the member is
///   ambiguous (raised by [`get_value_cell_in`]).
/// - `"value cell '{cell_name}' in '{template_name}' has no default expr"` if `default_expr` is `None`.
#[track_caller]
pub fn get_let_expr_in<'a>(
    module: &'a reify_compiler::CompiledModule,
    template_name: &str,
    cell_name: &str,
) -> &'a CompiledExpr {
    require_default_expr(
        get_value_cell_in(module, template_name, cell_name),
        template_name,
    )
}

/// THE single site of "expected at least one template in module", shared by
/// [`get_value_cell`] and [`get_let_expr`].
///
/// # Panics
/// - `"expected at least one template in module"` if `templates` is empty.
#[track_caller]
fn first_template(module: &reify_compiler::CompiledModule) -> &TopologyTemplate {
    module
        .templates
        .first()
        .expect("expected at least one template in module")
}

/// Retrieve the `ValueCellDecl` of a value cell by name from the module's FIRST template.
///
/// First-template convenience wrapper. Use [`get_value_cell_in`] to target a specific
/// template in a multi-template module, and [`get_value_cell_in_template`] when you hold a
/// `&TopologyTemplate` and no module. [`get_let_expr`] is the expr-only sibling: it
/// yields the cell's `default_expr` rather than the declaration, so it panics on a
/// defaultless cell where this function returns that cell as-is.
///
/// Resolves through [`try_get_value_cell_in_template`]; see its rustdoc for the
/// resolution contract.
///
/// # Panics
/// - `"expected at least one template in module"` if `templates` is empty.
/// - Panics from [`get_value_cell_in_template`] if the cell is absent or ambiguous.
#[track_caller]
pub fn get_value_cell<'a>(
    module: &'a reify_compiler::CompiledModule,
    cell_name: &str,
) -> &'a reify_compiler::ValueCellDecl {
    get_value_cell_in_template(first_template(module), cell_name)
}

/// Retrieve the compiled `default_expr` of any value cell by name from the first template.
///
/// Convenience wrapper that delegates to [`get_let_expr_in_template`] on the module's
/// first template. Use [`get_let_expr_in`] directly when the module has multiple
/// templates and you need to target a specific one. [`get_value_cell`] is the
/// declaration-level sibling.
///
/// Resolution and panic semantics for cell lookup: see [`get_let_expr_in_template`].
///
/// # Panics
/// - `"expected at least one template in module"` if `templates` is empty.
/// - Panics from [`get_let_expr_in_template`] if the cell is absent, ambiguous, or its
///   default expr is absent.
#[track_caller]
pub fn get_let_expr<'a>(
    module: &'a reify_compiler::CompiledModule,
    name: &str,
) -> &'a CompiledExpr {
    get_let_expr_in_template(first_template(module), name)
}

/// Retrieve the compiled function named `name` from `module`.
///
/// # Panics
/// - `"no function named '{name}' in module '{module.path}'; has: [...]"` if no function has
///   that name — the panic lists the name of every function the module does carry.
/// - `"ambiguous function name '{name}' in module '{module.path}'"` if more than one overload
///   shares that name, listing each overload's params.
#[track_caller]
pub fn get_function_in<'a>(
    module: &'a reify_compiler::CompiledModule,
    name: &str,
) -> &'a CompiledFunction {
    let matching: Vec<_> = module.functions.iter().filter(|f| f.name == name).collect();
    match matching.as_slice() {
        [] => {
            let available: Vec<&str> = module.functions.iter().map(|f| f.name.as_str()).collect();
            panic!(
                "no function named '{name}' in module '{}'; has: {available:?}",
                module.path
            )
        }
        [only] => only,
        many => {
            let params: Vec<_> = many.iter().map(|f| &f.params).collect();
            panic!(
                "ambiguous function name '{name}' in module '{}': {} overloads share this name, \
                 with params {params:?}; this lookup resolves on name alone, so disambiguate by \
                 searching `module.functions` for the desired params",
                module.path,
                many.len()
            )
        }
    }
}

/// Compute the axis-aligned bounding box of a tessellated [`reify_ir::Mesh`]
/// by scanning its flat `[x0,y0,z0,x1,y1,z1,...]` vertex buffer.
///
/// Shared replacement for the private `mesh_aabb` copies duplicated across
/// `reify-eval`'s e2e tests (task 4959; surfaced by task 3963 code review).
///
/// Uses `chunks_exact(3)` to walk the buffer, so if `mesh.vertices.len()` is
/// not a multiple of 3 the trailing partial vertex is silently ignored (see
/// `test_mesh_aabb_ignores_trailing_partial_vertex`).
///
/// # Panics
/// Panics if `mesh.vertices` is empty.
pub fn mesh_aabb(mesh: &reify_ir::Mesh) -> ([f32; 3], [f32; 3]) {
    assert!(!mesh.vertices.is_empty(), "mesh_aabb: vertex buffer is empty");
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in mesh.vertices.chunks_exact(3) {
        for axis in 0..3 {
            min[axis] = min[axis].min(v[axis]);
            max[axis] = max[axis].max(v[axis]);
        }
    }
    (min, max)
}

/// Look up the `Value` of a value cell by `(structure, member)` from an
/// [`reify_eval::EvalResult`]. Canonical replacement for the verbatim-duplicated
/// `cell_value` helper in `result_recovery_e2e.rs`, `result_fallback_e2e.rs`, and
/// `fallback_recovery_e2e.rs`, and the generalization of `parse_length_e2e.rs`'s
/// 1-arg variant (task 5182 / esc-4039-1).
/// # Panics
/// Panics if no cell named `{structure}.{member}` exists; the message lists
/// available cell names.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn cell_value(result: &reify_eval::EvalResult, structure: &str, member: &str) -> reify_ir::Value {
    let id = reify_core::ValueCellId::new(structure, member);
    let Some(value) = result.values.get(&id) else {
        panic!(
            "{structure}.{member} not found in eval result; available: {:?}",
            result.values.iter().map(|(k, _)| k.to_string()).collect::<Vec<_>>()
        )
    };
    value.clone()
}

/// Sorted `member` list of every cell `result` produced for `entity` — used to
/// make a missing-cell panic read as "mirror reintroduced" rather than
/// "cell renamed".
///
/// Canonical replacement for the verbatim-duplicated `members_of` helper in
/// `m8_3_stdlib_integration.rs` and `m8_4_stdlib_integration.rs` (task #5653;
/// surfaced by task #5582 code review).
#[cfg(feature = "eval-helpers")]
pub fn members_of(result: &reify_eval::EvalResult, entity: &str) -> Vec<String> {
    let mut members: Vec<String> = result
        .values
        .iter()
        .filter(|(id, _)| id.entity == entity)
        .map(|(id, _)| id.member.clone())
        .collect();
    members.sort();
    members
}

/// The SI magnitude of a resolved [`reify_ir::Value::Scalar`].
///
/// `what` is a caller-supplied label naming the cell under test; it is the
/// only fixture-specific context the panic carries, so each call site keeps
/// the diagnostic wording its own assertion needs. The `dimension` is
/// deliberately NOT validated — this projects the magnitude and nothing more.
/// A caller that needs a dimension check must assert it separately.
///
/// `#[track_caller]` keeps the panic's reported location at the test line
/// rather than inside this file; without it the promotion would be a
/// diagnostic regression against the inline matches it replaces, which
/// naturally report at the call site (task #6524).
///
/// # Panics
/// Panics if `value` is not a `Value::Scalar`; the message names both `what`
/// and the value actually observed. An unresolved `auto` surfaces here as
/// `Value::Undef`.
#[track_caller]
pub fn scalar_si(value: &reify_ir::Value, what: &str) -> f64 {
    match value {
        reify_ir::Value::Scalar { si_value, .. } => *si_value,
        other => panic!("{what}: expected a resolved Value::Scalar, got {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "eval-helpers")]
    use crate::fixtures::bracket_source;
    use crate::panic_capture::panic_message_of;
    #[cfg(feature = "eval-helpers")]
    use reify_core::{Diagnostic, DiagnosticCode, Severity};

    /// Build a `reify_eval::EvalResult` from the only two fields these unit
    /// tests ever vary. `EvalResult` derives no `Default`, so keeping its
    /// 5-field literal in exactly ONE place means a new field on the struct is
    /// a one-line fix here rather than an edit at every test site
    /// (task #5653 review).
    #[cfg(feature = "eval-helpers")]
    fn eval_result(
        values: reify_ir::ValueMap,
        diagnostics: Vec<reify_core::Diagnostic>,
    ) -> reify_eval::EvalResult {
        reify_eval::EvalResult {
            values,
            diagnostics,
            resolved_params: std::collections::HashMap::new(),
            objective_provenance: std::collections::HashMap::new(),
            structured_detail: vec![],
        }
    }

    /// `eval_result`'s sibling for `reify_eval::CheckResult` — the
    /// `assert_no_check_errors` tests below vary only `diagnostics`, so the same
    /// one-place-to-edit rationale as `eval_result` applies: `CheckResult`
    /// derives no `Default`, and open-coding its 5-field literal at each
    /// `#[should_panic]` site would make a new struct field an edit at every one
    /// of them (task #5653 review).
    #[cfg(feature = "eval-helpers")]
    fn check_result(diagnostics: Vec<reify_core::Diagnostic>) -> reify_eval::CheckResult {
        reify_eval::CheckResult {
            values: reify_ir::ValueMap::new(),
            constraint_results: vec![],
            diagnostics,
            resolved_params: std::collections::HashMap::new(),
            structured_detail: vec![],
        }
    }

    /// mesh_aabb: computes the correct (min, max) AABB over a known flat
    /// vertex buffer.
    #[test]
    fn test_mesh_aabb_known_bounds() {
        let mesh = reify_ir::Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 2.0, 3.0, -1.0, -2.0, -3.0],
            indices: vec![],
            normals: None,
        };
        let (min, max) = super::mesh_aabb(&mesh);
        assert_eq!(min, [-1.0, -2.0, -3.0], "unexpected min; got {min:?}");
        assert_eq!(max, [1.0, 2.0, 3.0], "unexpected max; got {max:?}");
    }

    /// mesh_aabb: panics on a mesh with an empty vertex buffer.
    #[test]
    #[should_panic(expected = "vertex buffer is empty")]
    fn test_mesh_aabb_empty_vertices_panics() {
        let mesh = reify_ir::Mesh {
            vertices: vec![],
            indices: vec![],
            normals: None,
        };
        let _ = super::mesh_aabb(&mesh);
    }

    /// mesh_aabb: a vertex buffer whose length is not a multiple of 3 is
    /// tolerated by silently ignoring the trailing partial vertex, since the
    /// scan uses `chunks_exact(3)`. Pins down this documented tolerance so a
    /// future change to the scan strategy doesn't shift it unnoticed.
    #[test]
    fn test_mesh_aabb_ignores_trailing_partial_vertex() {
        let mesh = reify_ir::Mesh {
            // Trailing lone `99.0` is a malformed partial vertex; it must not
            // affect min/max (e.g. by leaking into axis 0 of a phantom vertex).
            vertices: vec![0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 99.0],
            indices: vec![],
            normals: None,
        };
        let (min, max) = super::mesh_aabb(&mesh);
        assert_eq!(min, [0.0, 0.0, 0.0], "unexpected min; got {min:?}");
        assert_eq!(max, [1.0, 2.0, 3.0], "unexpected max; got {max:?}");
    }

    /// cell_value: returns the `Value` for a present `(structure, member)` cell.
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn cell_value_returns_value_for_present_cell() {
        use reify_ir::ValueMap;
        let mut values = ValueMap::new();
        values.insert(reify_core::ValueCellId::new("S", "x"), reify_ir::Value::Bool(true));
        let result = eval_result(values, vec![]);
        assert_eq!(super::cell_value(&result, "S", "x"), reify_ir::Value::Bool(true));
    }

    /// cell_value: panics (message naming the missing cell) when no cell named
    /// `{structure}.{member}` is present in the result's `ValueMap`.
    #[cfg(feature = "eval-helpers")]
    #[test]
    #[should_panic(expected = "not found in eval result")]
    fn cell_value_panics_on_absent_cell() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![]);
        let _ = super::cell_value(&result, "Nope", "missing");
    }

    /// members_of: the returned member list is sorted ascending, independent of
    /// the order the cells were inserted into the `ValueMap` (pins the explicit
    /// `members.sort()`, so the helper never leaks `ValueMap` iteration order
    /// into a panic message).
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn members_of_returns_sorted_members() {
        use reify_ir::ValueMap;
        let mut values = ValueMap::new();
        // Inserted in deliberately NON-ascending member order.
        values.insert(
            reify_core::ValueCellId::new("Flange.pos", "zone_shape"),
            reify_ir::Value::Bool(true),
        );
        values.insert(
            reify_core::ValueCellId::new("Flange.pos", "nominal_zone"),
            reify_ir::Value::Bool(true),
        );
        values.insert(
            reify_core::ValueCellId::new("Flange.pos", "feature"),
            reify_ir::Value::Bool(true),
        );
        let result = eval_result(values, vec![]);
        let members = super::members_of(&result, "Flange.pos");
        assert_eq!(
            members,
            vec!["feature", "nominal_zone", "zone_shape"],
            "members must come back sorted ascending; got {members:?}",
        );
    }

    /// members_of: only cells belonging to the queried entity are reported —
    /// a same-named member on a *different* entity must not leak in (pins the
    /// `id.entity == entity` filter).
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn members_of_filters_other_entities() {
        use reify_ir::ValueMap;
        let mut values = ValueMap::new();
        values.insert(
            reify_core::ValueCellId::new("Flange.pos", "a"),
            reify_ir::Value::Bool(true),
        );
        values.insert(
            reify_core::ValueCellId::new("Flange.flat", "b"),
            reify_ir::Value::Bool(true),
        );
        let result = eval_result(values, vec![]);
        let members = super::members_of(&result, "Flange.pos");
        assert_eq!(
            members,
            vec!["a"],
            "only Flange.pos's own members may be reported; got {members:?}",
        );
    }

    /// members_of: the entity filter is EXACT equality, not a prefix/ancestor
    /// match — a cell on the descendant entity `Flange.pos` must not be
    /// reported for the query `Flange`.
    ///
    /// This is the case the call sites actually depend on: `m8_3_stdlib_integration`
    /// asserts `members_of(&result, root)` is empty for the bare root names
    /// `Position` / `Flatness` / … to prove no standalone mirror ROOT entity was
    /// reintroduced. Under prefix semantics that assertion would instead fire on
    /// any entity merely *starting with* the root name, silently changing what it
    /// detects — and the sibling-only case above (`Flange.pos` vs `Flange.flat`)
    /// would not catch the swap, since neither name prefixes the other.
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn members_of_matches_entity_exactly_not_by_prefix() {
        use reify_ir::ValueMap;
        let mut values = ValueMap::new();
        values.insert(
            reify_core::ValueCellId::new("Flange", "own"),
            reify_ir::Value::Bool(true),
        );
        values.insert(
            reify_core::ValueCellId::new("Flange.pos", "descendant"),
            reify_ir::Value::Bool(true),
        );
        let result = eval_result(values, vec![]);
        let members = super::members_of(&result, "Flange");
        assert_eq!(
            members,
            vec!["own"],
            "querying `Flange` must report only its OWN members, never the \
             descendant entity `Flange.pos`'s — the filter is `==`, not \
             `starts_with`; got {members:?}",
        );
    }

    /// members_of: an entity with no cells yields an empty `Vec` rather than
    /// panicking — the contract difference from its neighbour `cell_value`,
    /// which panics on a missing cell. Every call site invokes `members_of`
    /// *inside* a panic-message formatter, so a panic here would mask the
    /// caller's own diagnostic.
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn members_of_returns_empty_for_unknown_entity() {
        use reify_ir::ValueMap;
        let mut values = ValueMap::new();
        values.insert(
            reify_core::ValueCellId::new("Flange.pos", "a"),
            reify_ir::Value::Bool(true),
        );
        let result = eval_result(values, vec![]);
        let members = super::members_of(&result, "NoSuchEntity");
        assert!(
            members.is_empty(),
            "an unknown entity must yield an empty list, not panic; got {members:?}",
        );
    }

    // ── scalar_si ─────────────────────────────────────────────────────────
    //
    // Task #6524. `scalar_si` projects the SI magnitude out of a
    // `Value::Scalar` and panics on anything else. The cases below pin its
    // three properties: the exact magnitude comes back, the panic is
    // diagnosable, and the dimension is deliberately not inspected.

    /// `scalar_si` returns the `si_value` field verbatim.
    ///
    /// `assert_eq!` on the f64 is deliberate: the helper only projects a
    /// field out and does no arithmetic, so there is no rounding to tolerate
    /// and an approximate comparison would weaken the pin.
    #[test]
    fn scalar_si_returns_si_magnitude_of_scalar() {
        let value = reify_ir::Value::Scalar {
            si_value: 0.007,
            dimension: reify_core::DimensionVector::LENGTH,
        };
        assert_eq!(
            super::scalar_si(&value, "gain"),
            0.007,
            "scalar_si must return si_value unchanged",
        );
    }

    /// A non-`Scalar` value panics with a message naming BOTH the caller's
    /// `what` label and the value that was actually there — the two facts
    /// that make the failure diagnosable without a rerun. Asserting both is
    /// why `panic_message_of` is used here instead of
    /// `#[should_panic(expected = ..)]`.
    #[test]
    fn scalar_si_panics_naming_label_and_observed_value() {
        let message = panic_message_of(|| {
            let _ = super::scalar_si(&reify_ir::Value::Undef, "E.__connector_0.gain");
        });
        assert!(message.contains("E.__connector_0.gain"), "{message}");
        assert!(message.contains("Undef"), "{message}");
    }

    /// The helper projects the magnitude and does NOT validate the dimension:
    /// a non-LENGTH `Scalar` returns its `si_value` just the same. A caller
    /// needing a dimension check must assert it separately.
    #[test]
    fn scalar_si_ignores_dimension() {
        let value = reify_ir::Value::Scalar {
            si_value: 2.5e6,
            dimension: reify_core::DimensionVector::PRESSURE,
        };
        assert_eq!(
            super::scalar_si(&value, "material.e1"),
            2.5e6,
            "dimension must not affect the projected magnitude",
        );
    }

    /// assert_no_eval_errors should not panic when the result has no diagnostics.
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_assert_no_eval_errors_passes_on_clean_result() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![]);
        super::assert_no_eval_errors(&result);
    }

    /// assert_no_eval_errors should panic (with message containing "eval errors")
    /// when the result contains at least one Error-severity diagnostic.
    #[cfg(feature = "eval-helpers")]
    #[test]
    #[should_panic(expected = "eval errors")]
    fn test_assert_no_eval_errors_panics_on_error_diagnostic() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![Diagnostic::error("something went wrong")]);
        super::assert_no_eval_errors(&result);
    }

    /// assert_no_check_errors should not panic when the CheckResult has no diagnostics.
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_assert_no_check_errors_passes_on_clean_result() {
        let result = check_result(vec![]);
        super::assert_no_check_errors(&result);
    }

    /// assert_no_check_errors should panic (with message containing "check errors")
    /// when the CheckResult contains at least one Error-severity diagnostic.
    #[cfg(feature = "eval-helpers")]
    #[test]
    #[should_panic(expected = "check errors")]
    fn test_assert_no_check_errors_panics_on_error_diagnostic() {
        let result = check_result(vec![Diagnostic::error("something went wrong")]);
        super::assert_no_check_errors(&result);
    }

    /// assert_no_check_errors should not panic when the CheckResult has only warnings
    /// (no Error-severity diagnostics).
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_assert_no_check_errors_passes_with_warnings_only() {
        let result = check_result(vec![Diagnostic::warning("just a warning")]);
        // Should not panic — warnings are not errors
        super::assert_no_check_errors(&result);
    }

    /// assert_no_eval_errors should not panic when the result has only warnings
    /// (no Error-severity diagnostics).
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_assert_no_eval_errors_ignores_warnings() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![Diagnostic::warning("just a warning")]);
        // Should not panic — warnings are not errors
        super::assert_no_eval_errors(&result);
    }

    /// assert_eval_clean should not panic when the result has no diagnostics.
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_assert_eval_clean_passes_on_empty_result() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![]);
        super::assert_eval_clean(&result);
    }

    /// assert_eval_clean should panic when the result has a Warning diagnostic —
    /// it is stricter than assert_no_eval_errors.
    #[cfg(feature = "eval-helpers")]
    #[test]
    #[should_panic(expected = "expected no diagnostics")]
    fn test_assert_eval_clean_panics_on_warning() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![Diagnostic::warning("just a warning")]);
        super::assert_eval_clean(&result);
    }

    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_eval_source() {
        let result = super::eval_source(bracket_source());
        assert!(
            !result.values.is_empty(),
            "eval_source should produce non-empty values for bracket source"
        );
    }

    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_check_source() {
        let result = super::check_source(bracket_source());
        assert!(
            !result.constraint_results.is_empty(),
            "check_source should produce non-empty constraint_results for bracket source"
        );
    }

    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_check_source_with_stdlib() {
        // Source referencing stdlib trait MaterialSpec with a constraint.
        let source = r#"structure Steel : MaterialSpec {
            param density : Density = 7850kg/m^3
            param name: String = "Steel"
            constraint density > 0
        }"#;
        let result = super::check_source_with_stdlib(source);
        assert!(
            !result.constraint_results.is_empty(),
            "check_source_with_stdlib should produce constraint_results"
        );
    }

    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_make_engine() {
        // Use a simple non-geometry source to avoid coupling to bracket fixture shape.
        let source = "structure S { param x: Length = 42mm }";
        let compiled = crate::compile::parse_and_compile(source);
        let mut engine = super::make_engine();
        let result = engine.eval(&compiled);
        assert!(
            !result.values.is_empty(),
            "engine.eval should produce non-empty values"
        );
    }

    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_make_simple_engine() {
        use reify_ir::Satisfaction;
        let compiled = crate::compile::parse_and_compile(bracket_source());
        let mut engine = super::make_simple_engine();
        let result = engine.check(&compiled);
        assert!(
            !result.constraint_results.is_empty(),
            "engine.check should produce non-empty constraint_results for bracket source"
        );
        for entry in &result.constraint_results {
            assert_eq!(
                entry.satisfaction,
                Satisfaction::Satisfied,
                "constraint {} should be Satisfied under SimpleConstraintChecker, got {:?}",
                entry.id,
                entry.satisfaction
            );
        }
    }

    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_make_engine_with_mock_kernel_surfaces_the_mock_kernels_canned_mesh() {
        let compiled = crate::compile::parse_and_compile(
            r#"structure def OneBox { let body = box(10mm, 10mm, 10mm) }"#,
        );
        let result = super::make_engine_with_mock_kernel().tessellate_realizations(&compiled);
        let errors = crate::diagnostics::collect_errors(&result.diagnostics);
        assert!(
            errors.is_empty(),
            "tessellating a dimensioned box must produce zero Error diagnostics; got: {errors:?}"
        );
        assert!(
            !result.meshes.is_empty(),
            "an engine with a geometry kernel must surface the `body` mesh; got none (a kernel-less engine returns empty meshes)"
        );
        let canned = super::mesh_aabb(&crate::mocks::minimal_valid_mesh(true));
        for surface in &result.meshes {
            assert_eq!(
                super::mesh_aabb(&surface.mesh),
                canned,
                "surface {} must carry MockGeometryKernel's canned tetrahedron",
                surface.entity_path
            );
        }
    }

    /// Negative test: a constraint that is definitively false should produce
    /// `Satisfaction::Violated` under `SimpleConstraintChecker`, differentiating
    /// it from `MockConstraintChecker` (which only tracks, never really evaluates).
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_make_simple_engine_violated_constraint() {
        use reify_ir::Satisfaction;

        let source = r#"structure Bad {
            param a: Real = 1.0
            constraint a > 2.0
        }"#;

        let result = super::check_source(source);

        // Must produce exactly 1 constraint result
        assert_eq!(
            result.constraint_results.len(),
            1,
            "expected exactly 1 constraint result, got {}",
            result.constraint_results.len()
        );

        // That constraint must be Violated (1.0 > 2.0 is false)
        assert_eq!(
            result.constraint_results[0].satisfaction,
            Satisfaction::Violated,
            "constraint should be Violated (1.0 > 2.0 is false), got {:?}",
            result.constraint_results[0].satisfaction
        );
    }

    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_check_source_satisfied() {
        use reify_ir::Satisfaction;
        let result = super::check_source(bracket_source());
        assert!(
            !result.constraint_results.is_empty(),
            "check_source should produce non-empty constraint_results for bracket source"
        );
        for entry in &result.constraint_results {
            assert_eq!(
                entry.satisfaction,
                Satisfaction::Satisfied,
                "constraint {} should be Satisfied via check_source",
                entry.id,
            );
        }
    }

    #[cfg(feature = "eval-helpers")]
    #[test]
    #[should_panic(expected = "parse errors")]
    fn test_eval_source_panics_on_invalid_source() {
        super::eval_source("not valid {");
    }

    #[cfg(feature = "eval-helpers")]
    #[test]
    #[should_panic(expected = "parse errors")]
    fn test_check_source_panics_on_invalid_source() {
        super::check_source("not valid {");
    }

    // ── build_against_mock_kernel ─────────────────────────────────────────

    /// build_against_mock_kernel: a clean single-op source yields NO Error
    /// diagnostics in slot 1 and the emitted `Box` op in slot 2.
    ///
    /// Non-empty ops PAIRED with empty errors is what discriminates here: two
    /// slots sourced from the same place, or returned the wrong way round,
    /// cannot satisfy both halves at once.
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_build_against_mock_kernel_returns_build_diagnostics_and_the_emitted_ops() {
        let (diagnostics, ops) = super::build_against_mock_kernel(crate::compile::parse_and_compile(
            r#"structure def OneBox { let body = box(10mm, 10mm, 10mm) }"#,
        ));

        let errors = crate::diagnostics::collect_errors(&diagnostics);
        assert!(
            errors.is_empty(),
            "a dimensioned box must build with zero Error diagnostics; got: {errors:?}"
        );
        let boxes: Vec<_> = ops
            .iter()
            .filter(|op| matches!(op, reify_ir::GeometryOp::Box { .. }))
            .collect();
        assert_eq!(
            boxes.len(),
            1,
            "slot 2 must carry the ops that actually reached the kernel; got: {ops:?}"
        );
    }

    /// build_against_mock_kernel: composed with
    /// [`crate::compile::compile_expecting_only_arg_type_mismatch`], slot 1 carries the
    /// EVAL layer's `DimensionedArgRejected` and NOT the COMPILE layer's
    /// `ArgTypeMismatch`.
    ///
    /// This is what proves slot 1 is `BuildResult.diagnostics` rather than the
    /// incoming `compiled.diagnostics` forwarded through. The test above passes
    /// either way, since a clean source has nothing at either layer; only a
    /// fixture that is rejected at BOTH layers separates them. A caller that
    /// filters on `DimensionedArgRejected` would find no needle in a helper that
    /// returned the compile diagnostics — leaving PRD decision D2's two-layer
    /// observability unobservable from here.
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_build_against_mock_kernel_returns_eval_layer_diagnostics_not_compile_layer_ones() {
        let (diagnostics, _ops) =
            super::build_against_mock_kernel(crate::compile::compile_expecting_only_arg_type_mismatch(
                crate::fixtures::bare_fillet_source(),
                "modify/sweep magnitude",
            ));

        assert!(
            diagnostics.iter().any(|d| d.severity == Severity::Error
                && d.code == Some(DiagnosticCode::DimensionedArgRejected)),
            "slot 1 must be BuildResult.diagnostics — the EVAL-layer gate's \
             DimensionedArgRejected; got: {diagnostics:?}"
        );
        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code == Some(DiagnosticCode::ArgTypeMismatch)),
            "slot 1 must NOT be the incoming compile diagnostics forwarded through: the \
             COMPILE-layer ArgTypeMismatch belongs to the returned module's own \
             `diagnostics`, and merging the layers makes \"which layer rejected this?\" \
             unanswerable from the code alone (PRD D2); got: {diagnostics:?}"
        );
    }

    // ── run_modify_pipeline smoke ─────────────────────────────────────────

    /// Smoke test for `run_modify_pipeline`: verifies the helper produces 2 ops
    /// and that ops[1].op matches the expected GeometryOp variant for both
    /// Chamfer and Fillet kinds.
    #[cfg(feature = "eval-helpers")]
    #[test]
    fn test_run_modify_pipeline_smoke() {
        use reify_compiler::ModifyKind;
        use reify_core::Type;
        use reify_ir::GeometryOp;
        let mm_literal =
            |v: f64| reify_ir::CompiledExpr::literal(crate::values::mm(v), Type::length());

        // Chamfer: expect 2 ops, ops[1] is GeometryOp::Chamfer
        let (_result, ops) = super::run_modify_pipeline(
            ModifyKind::Chamfer,
            vec![("distance".into(), mm_literal(3.0))],
        );
        assert_eq!(
            ops.len(),
            2,
            "expected 2 ops for Chamfer pipeline, got {}",
            ops.len()
        );
        assert!(
            matches!(ops[1].op, GeometryOp::Chamfer { .. }),
            "expected ops[1].op to be GeometryOp::Chamfer, got {:?}",
            ops[1].op
        );

        // Fillet: expect 2 ops, ops[1] is GeometryOp::Fillet
        let (_result, ops) = super::run_modify_pipeline(
            ModifyKind::Fillet,
            vec![("radius".into(), mm_literal(3.0))],
        );
        assert_eq!(
            ops.len(),
            2,
            "expected 2 ops for Fillet pipeline, got {}",
            ops.len()
        );
        assert!(
            matches!(ops[1].op, GeometryOp::Fillet { .. }),
            "expected ops[1].op to be GeometryOp::Fillet, got {:?}",
            ops[1].op
        );

        // Shell: expect 2 ops, ops[1] is GeometryOp::Shell
        // Shell only requires a `thickness` length arg; face indices are optional.
        // Draft and Thicken are not included here: Draft requires a plane handle
        // resolved from `step_handles.last()` (which in a 2-op pipeline is the Box
        // handle — valid, but the arg shape differs), and Thicken shares the same
        // structure as Shell without the face-list complexity.  Shell provides
        // sufficient additional coverage of the dispatch path.
        let (_result, ops) = super::run_modify_pipeline(
            ModifyKind::Shell,
            vec![("thickness".into(), mm_literal(2.0))],
        );
        assert_eq!(
            ops.len(),
            2,
            "expected 2 ops for Shell pipeline, got {}",
            ops.len()
        );
        assert!(
            matches!(ops[1].op, GeometryOp::Shell { .. }),
            "expected ops[1].op to be GeometryOp::Shell, got {:?}",
            ops[1].op
        );
    }
}
