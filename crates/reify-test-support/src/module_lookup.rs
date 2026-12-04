//! Look up declarations in compiled output by name: value cells, default exprs,
//! functions, and the value refs an expression reads.

use reify_compiler::TopologyTemplate;
use reify_ir::{CompiledExpr, CompiledExprKind, CompiledFunction};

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
///
/// [`compile_first_template`]: crate::compile_first_template
/// [`compile_template`]: crate::compile_template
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
///
/// [`compile_first_template`]: crate::compile_first_template
/// [`compile_template`]: crate::compile_template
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

#[cfg(test)]
mod tests {
    use crate::compile::{
        compile_first_template, compile_source, compile_source_named, compile_template,
    };
    use crate::diagnostics::assert_no_diagnostics;
    use crate::panic_capture::panic_message_of;

    // ── get_value_cell_in ─────────────────────────────────────────────────
    // Cell resolution is shared by every value-cell entry point; see
    // try_get_value_cell_in_template's rustdoc. The not-found panic's
    // available-cells list and the defaultless-cell pass-through are pinned
    // once, on get_value_cell_in_template, which owns them. The ambiguity
    // abort and the own-cell tie-break are pinned once too, on
    // try_get_value_cell_in_template, which raises and applies them.

    /// Shared fixture: two templates both declare `w` with different values, so a
    /// wrong-template resolution is observable in the assertion.
    const ALPHA_BETA_W: &str = r#"
        structure Alpha { let w = 1.5 }
        structure Beta  { let w = 2.7 }
    "#;

    /// Asserts `expr` is `CompiledExprKind::Literal(Value::Real(expected))`.
    /// Shared by every test that resolves a real-literal default expr and
    /// checks its value — the module's single real-literal comparison policy
    /// (exact equality: both sides come from the same literal parse, so no
    /// epsilon is needed).
    fn assert_real_literal(expr: &reify_ir::CompiledExpr, expected: f64) {
        use reify_ir::{CompiledExprKind, Value};

        match &expr.kind {
            CompiledExprKind::Literal(Value::Real(v)) => {
                assert_eq!(*v, expected, "expected literal {expected}, got {v}")
            }
            other => {
                panic!("expected CompiledExprKind::Literal(Value::Real({expected})), got {other:?}")
            }
        }
    }

    /// Resolves `Beta.w` and asserts `kind`, `cell_type`, and the default expr literal.
    #[test]
    fn test_get_value_cell_in_returns_cell_from_named_template() {
        let module = compile_source(ALPHA_BETA_W);
        let cell = super::get_value_cell_in(&module, "Beta", "w");
        assert_eq!(
            cell.kind,
            reify_compiler::ValueCellKind::Let,
            "expected cell.kind == ValueCellKind::Let for Beta.w (pins that the \
             helper returns the full declaration, not just an expr), got {:?}",
            cell.kind
        );
        assert_eq!(
            cell.cell_type,
            reify_core::Type::dimensionless_scalar(),
            "expected cell_type == Type::dimensionless_scalar() for Beta.w, got {:?}",
            cell.cell_type
        );
        assert_real_literal(
            cell.default_expr
                .as_ref()
                .expect("Beta.w should have a default expr"),
            2.7,
        );
    }

    /// get_value_cell_in should panic with "no template named" when the template
    /// name does not match any template in the module.
    #[test]
    #[should_panic(expected = "no template named")]
    fn test_get_value_cell_in_panics_on_missing_template() {
        let source = r#"structure S { let v = 1.0 }"#;
        let module = compile_source(source);
        super::get_value_cell_in(&module, "DoesNotExist", "v");
    }

    /// get_value_cell_in should panic with "no value cell named" when the cell
    /// name does not match any value cell in the named template.
    #[test]
    #[should_panic(expected = "no value cell named")]
    fn test_get_value_cell_in_panics_on_missing_cell() {
        let source = r#"structure S { let x = 1.0 }"#;
        let module = compile_source(source);
        super::get_value_cell_in(&module, "S", "y");
    }

    /// Shared fixture: a module with template `S` and an `auto_param` cell `x`,
    /// the only way to produce a `default_expr: None` cell in compiled output.
    fn auto_param_module() -> reify_compiler::CompiledModule {
        use reify_core::{ModulePath, Type};
        let template = crate::builders::TopologyTemplateBuilder::new("S")
            .auto_param("S", "x", Type::dimensionless_scalar())
            .build();
        let cell = template
            .value_cells
            .iter()
            .find(|vc| vc.id.member == "x")
            .expect("auto_param should have added cell 'x'");
        assert!(
            cell.default_expr.is_none(),
            "auto_param must produce default_expr = None for this fixture's intent"
        );
        crate::builders::CompiledModuleBuilder::new(ModulePath::single("test"))
            .template(template)
            .build()
    }

    // ── get_value_cell ────────────────────────────────────────────────────

    /// Resolves `w` from the FIRST template: Alpha's 1.5, not Beta's 2.7, so
    /// first-template selection is observable in the literal.
    #[test]
    fn test_get_value_cell_uses_first_template() {
        let module = compile_source(ALPHA_BETA_W);
        let cell = super::get_value_cell(&module, "w");
        assert_eq!(
            cell.kind,
            reify_compiler::ValueCellKind::Let,
            "expected cell.kind == ValueCellKind::Let for Alpha.w (pins that the \
             helper returns the full declaration, not just an expr), got {:?}",
            cell.kind
        );
        assert_real_literal(
            cell.default_expr
                .as_ref()
                .expect("Alpha.w should have a default expr"),
            1.5,
        );
    }

    /// A cell declared only in the SECOND template is unreachable: the
    /// wrapper looks inside the first template alone.
    #[test]
    #[should_panic(expected = "no value cell named")]
    fn test_get_value_cell_does_not_search_other_templates() {
        let source = r#"
            structure Alpha { let a = 1.5 }
            structure Beta  { let b = 2.7 }
        "#;
        let module = compile_source(source);
        super::get_value_cell(&module, "b");
    }

    #[test]
    #[should_panic(expected = "expected at least one template")]
    fn test_get_value_cell_panics_on_empty_templates() {
        use reify_core::ModulePath;
        let module =
            crate::builders::CompiledModuleBuilder::new(ModulePath::single("empty")).build();
        super::get_value_cell(&module, "anything");
    }

    // ── get_value_cell_in_template / try_get_value_cell_in_template ───────

    /// Resolves a cell from a template the caller holds DIRECTLY, with no
    /// module in scope — the case `get_value_cell_in` cannot serve, because
    /// `compile_first_template` consumes the module it compiled. Asserts the
    /// full declaration comes back (kind, cell_type and default expr), not
    /// just the expr `get_let_expr_in_template` would yield.
    #[test]
    fn test_get_value_cell_in_template_returns_cell_from_held_template() {
        let (template, _) = compile_first_template(r#"structure Alpha { let v = 1.5 }"#);
        let cell = super::get_value_cell_in_template(&template, "v");
        assert_eq!(
            cell.kind,
            reify_compiler::ValueCellKind::Let,
            "expected cell.kind == ValueCellKind::Let for Alpha.v (pins that the \
             helper returns the full declaration, not just an expr), got {:?}",
            cell.kind
        );
        assert_eq!(
            cell.cell_type,
            reify_core::Type::dimensionless_scalar(),
            "expected cell_type == Type::dimensionless_scalar() for Alpha.v, got {:?}",
            cell.cell_type
        );
        assert_real_literal(
            cell.default_expr
                .as_ref()
                .expect("Alpha.v should have a default expr"),
            1.5,
        );
    }

    /// A defaultless cell (an `auto` param) comes back as-is rather than
    /// panicking: the declaration-level helpers resolve declarations, so "has
    /// no default expr" stays the `get_let_expr*` family's panic. This is the
    /// one behaviour separating `get_value_cell*` from its expr-only sibling.
    #[test]
    fn test_get_value_cell_in_template_returns_cell_with_no_default_expr() {
        let module = auto_param_module();
        let template = module
            .templates
            .first()
            .expect("auto_param_module builds exactly one template");
        let cell = super::get_value_cell_in_template(template, "x");
        assert!(
            cell.default_expr.is_none(),
            "auto_param_module's fixture guarantees default_expr = None; \
             get_value_cell_in_template must return the cell as-is, not synthesize a default"
        );
    }

    /// The shared ambiguity fixture: two value cells share member "x", under
    /// entities "First" and "Second" of one "Bracket" template. Neither entity
    /// is the template's own, so the own-cell tie-break cannot resolve "x" and
    /// the lookup must abort rather than silently return one of the two.
    fn ambiguous_x_template() -> reify_compiler::TopologyTemplate {
        use reify_core::Type;
        use reify_ir::{CompiledExpr, Value};

        crate::builders::TopologyTemplateBuilder::new("Bracket")
            .param(
                "First",
                "x",
                Type::dimensionless_scalar(),
                Some(CompiledExpr::literal(
                    Value::Real(1.5),
                    Type::dimensionless_scalar(),
                )),
            )
            .param(
                "Second",
                "x",
                Type::Int,
                Some(CompiledExpr::literal(Value::Int(1), Type::Int)),
            )
            .build()
    }

    /// Pins that the not-found panic enumerates the template's actual cells
    /// as `entity.member`, rather than an empty or truncated list — that
    /// `; has: [...]` suffix is what makes a missing-cell failure diagnosable
    /// without a reproduction run.
    #[test]
    #[should_panic(expected = "[\"First.x\", \"Second.x\"]")]
    fn test_get_value_cell_in_template_missing_cell_panic_lists_available_cells() {
        super::get_value_cell_in_template(&ambiguous_x_template(), "y");
    }

    /// The tolerant variant yields the declaration for a present member.
    #[test]
    fn test_try_get_value_cell_in_template_returns_some_for_present_member() {
        let (template, _) = compile_first_template(r#"structure Alpha { let v = 1.5 }"#);
        let cell = super::try_get_value_cell_in_template(&template, "v")
            .expect("Alpha declares 'v', so the tolerant lookup must yield it");
        assert_eq!(
            cell.id.member, "v",
            "expected the cell named 'v', got {:?}",
            cell.id.member
        );
    }

    /// `None` for an absent member, with NO panic — the whole point of the
    /// tolerant variant, and the only way a caller can assert a cell is
    /// ABSENT (as `guard_compilation.rs` does for guarded params).
    #[test]
    fn test_try_get_value_cell_in_template_returns_none_for_absent_member() {
        let (template, _) = compile_first_template(r#"structure Alpha { let v = 1.5 }"#);
        assert!(
            super::try_get_value_cell_in_template(&template, "nope").is_none(),
            "expected None for a member 'Alpha' does not declare"
        );
    }

    /// Ambiguity is NOT folded into `None`: the tolerant variant still
    /// panics on a collision, so `None` means ABSENT and only absent. A
    /// caller checking absence can therefore never read "no such cell" when
    /// the truth is "two cells matched".
    #[test]
    #[should_panic(expected = "ambiguous cell name")]
    fn test_try_get_value_cell_in_template_panics_on_ambiguous_member() {
        let _ = super::try_get_value_cell_in_template(&ambiguous_x_template(), "x");
    }

    /// Pins that the ambiguity panic is actionable: it lists the colliding
    /// `id.entity` values, in `value_cells` order. A maintainer who hits it
    /// then learns which entities collided, not just that a collision
    /// happened, and need not reproduce it by hand to disambiguate.
    #[test]
    #[should_panic(expected = "[\"First\", \"Second\"]")]
    fn test_try_get_value_cell_in_template_ambiguity_panic_names_colliding_entities() {
        let _ = super::try_get_value_cell_in_template(&ambiguous_x_template(), "x");
    }

    /// Two cells both claiming the template's own entity (`Bracket`) stay
    /// ambiguous: picking the first of them would be silently wrong.
    ///
    /// Builder-only fixture — the compiler never emits two cells with one id.
    #[test]
    #[should_panic(expected = "ambiguous cell name")]
    fn test_try_get_value_cell_in_template_panics_when_two_cells_claim_the_templates_own_entity() {
        use reify_core::Type;
        use reify_ir::{CompiledExpr, Value};

        let template = crate::builders::TopologyTemplateBuilder::new("Bracket")
            .param(
                "Bracket",
                "x",
                Type::dimensionless_scalar(),
                Some(CompiledExpr::literal(
                    Value::Real(1.5),
                    Type::dimensionless_scalar(),
                )),
            )
            .param(
                "Bracket",
                "x",
                Type::Int,
                Some(CompiledExpr::literal(Value::Int(1), Type::Int)),
            )
            .build();

        let _ = super::try_get_value_cell_in_template(&template, "x");
    }

    /// A scoped sub cell (`Manifold.v.area`) colliding with the template's own
    /// cell (`Manifold.area`) on member `area` resolves to the own cell: the
    /// returned declaration IS that cell, not the scoped one (which is
    /// defaultless) and not whichever cell comes first.
    ///
    /// The precondition pins the shape of the collision (`sub v` precedes the
    /// parent's own `let area`), so the test cannot pass vacuously or by
    /// first-match resolution.
    #[test]
    fn test_try_get_value_cell_in_template_prefers_templates_own_cell_over_scoped_sub_cell() {
        use reify_core::ValueCellId;

        let source = r#"
            structure def Vent { param area : Length = 1mm }
            structure def Manifold {
                sub v : Vent { area = auto }
                let area = 2mm
            }
        "#;
        let (template, diags) = compile_template(source, "Manifold");
        assert_no_diagnostics(&diags, "Vent/Manifold fixture");

        let colliding_ids: Vec<ValueCellId> = template
            .value_cells
            .iter()
            .filter(|vc| vc.id.member == "area")
            .map(|vc| vc.id.clone())
            .collect();
        assert_eq!(
            colliding_ids,
            vec![
                ValueCellId::new("Manifold.v", "area"),
                ValueCellId::new("Manifold", "area"),
            ],
            "precondition: the scoped cell must collide with, and precede, the own cell"
        );
        let own_cell = template
            .value_cells
            .iter()
            .find(|vc| vc.id == ValueCellId::new("Manifold", "area"))
            .expect("Manifold's own 'area' cell");

        let cell = super::try_get_value_cell_in_template(&template, "area")
            .expect("Manifold declares 'area'");

        assert!(
            std::ptr::eq(cell, own_cell),
            "expected Manifold's own 'area' cell, got {:?}",
            cell.id
        );
    }

    // ── get_let_expr_in_template ────────────────────────────────────────────
    // Not-found is pinned on get_value_cell_in_template and get_let_expr_in,
    // has-no-default on get_let_expr_in; see the get_value_cell_in header.

    /// get_let_expr_in_template should return the default_expr of the named
    /// cell directly from a template the caller already holds (no module or
    /// template-name resolution step).
    /// The fixture uses a real-form literal (`1.5`) because the assertion is on
    /// `result_type`: `classify_number_literal` (reify-ast/src/decl.rs) maps any
    /// real-form token — one containing `.`, `e`, or `E`, whole-number or not —
    /// to `Real`, and only integer-form tokens (`1`) reach the `Int` branch. So
    /// `1.0` would work here too; `1` would not.
    #[test]
    fn test_get_let_expr_in_template_finds_cell() {
        let (template, _) = compile_first_template(r#"structure Alpha { let v = 1.5 }"#);
        let expr = super::get_let_expr_in_template(&template, "v");
        assert_eq!(
            expr.result_type,
            reify_core::Type::dimensionless_scalar(),
            "expected result_type == Type::dimensionless_scalar() for Alpha.v, got {:?}",
            expr.result_type
        );
    }

    /// With no same-named parent cell, two scoped sub `Auto` cells of one
    /// member stay ambiguous: neither is the template's own. Both are
    /// defaultless, so the ambiguity check must fire before the `default_expr`
    /// deref — not after — or this fixture would report a missing default
    /// instead of an ambiguity.
    ///
    /// The zero-diagnostics assertion below is a precondition guard: it
    /// keeps a fixture that stops compiling cleanly from being misread as
    /// this test failing to detect the ambiguity, rather than failing on the
    /// precondition with a message naming the actual diagnostics.
    #[test]
    fn test_lookup_still_panics_when_no_colliding_cell_is_the_templates_own() {
        let source = r#"
            structure def Vent { param area : Length = 1mm }
            structure def Manifold {
                sub v : Vent { area = auto }
                sub w : Vent { area = auto }
            }
        "#;
        let module = compile_source(source);
        assert_no_diagnostics(&module.diagnostics, "two-subs Vent/Manifold fixture");

        let message = panic_message_of(|| {
            super::get_let_expr_in(&module, "Manifold", "area");
        });

        assert!(
            message.contains("ambiguous cell name 'area'"),
            "expected an ambiguity panic, got: {message}"
        );
        assert!(
            message.contains("[\"Manifold.v\", \"Manifold.w\"]"),
            "panic message should name the colliding entities, got: {message}"
        );
        assert!(
            !message.contains("has no default expr"),
            "ambiguity must be reported before the missing default, got: {message}"
        );
    }

    // ── get_let_expr_in ───────────────────────────────────────────────────

    /// Resolves `Beta.w` across multiple templates and asserts `result_type` and the literal.
    #[test]
    fn test_get_let_expr_in_finds_named_template() {
        let module = compile_source(ALPHA_BETA_W);
        let expr = super::get_let_expr_in(&module, "Beta", "w");
        assert_eq!(
            expr.result_type,
            reify_core::Type::dimensionless_scalar(),
            "expected result_type == Type::dimensionless_scalar() for Beta.w, got {:?}",
            expr.result_type
        );
        assert_real_literal(expr, 2.7);
    }

    /// get_let_expr_in should panic with "no template named" when the template
    /// name does not match any template in the module. This panic is now raised
    /// by get_value_cell_in (see its own tests above); kept here too as a
    /// deliberate API-contract guard on get_let_expr_in's own public panic
    /// behaviour, independent of its current delegating implementation.
    #[test]
    #[should_panic(expected = "no template named")]
    fn test_get_let_expr_in_panics_on_missing_template() {
        let source = r#"structure S { let v = 1.0 }"#;
        let module = compile_source(source);
        super::get_let_expr_in(&module, "DoesNotExist", "v");
    }

    /// get_let_expr_in should panic with "no value cell named" when the cell
    /// name does not match any value cell in the named template. Same
    /// deliberate API-contract guard rationale as the "no template named" test
    /// above.
    #[test]
    #[should_panic(expected = "no value cell named")]
    fn test_get_let_expr_in_panics_on_missing_cell() {
        let source = r#"structure S { let x = 1.0 }"#;
        let module = compile_source(source);
        super::get_let_expr_in(&module, "S", "y");
    }

    /// Asserts a panic with "has no default expr" when the cell's default_expr is None.
    #[test]
    #[should_panic(expected = "has no default expr")]
    fn test_get_let_expr_in_panics_on_missing_default_expr() {
        let module = auto_param_module();
        super::get_let_expr_in(&module, "S", "x");
    }

    /// get_let_expr_in resolves a defaulted `param` cell exactly like a `let`
    /// binding: lookup keys on `vc.id.member`, not cell kind, so lets and
    /// defaulted params resolve identically. Fixture mirrors reify-compiler's
    /// `constant_compile_tests::user_param_pi_shadows_builtin`.
    #[test]
    fn test_get_let_expr_in_resolves_defaulted_param_cell() {
        use reify_compiler::ValueCellKind;

        let source = "structure S {\n  param pi: Real = 1.5\n  let x = pi\n}";
        let module = compile_source(source);
        // Precondition: 'pi' really is a param cell carrying a default_expr,
        // not a let — otherwise this test would pass for the wrong reason.
        let cell = module
            .templates
            .first()
            .expect("expected at least one template")
            .value_cells
            .iter()
            .find(|vc| vc.id.member == "pi")
            .expect("compiled module should have a value cell named 'pi'");
        assert_eq!(
            cell.kind,
            ValueCellKind::Param,
            "expected 'pi' to be a param cell, got {:?}",
            cell.kind
        );
        assert!(
            cell.default_expr.is_some(),
            "expected 'pi' param cell to carry a default_expr"
        );

        let expr = super::get_let_expr_in(&module, "S", "pi");
        assert_real_literal(expr, 1.5);
    }

    // ── get_let_expr ─────────────────────────────────────────────────────

    /// get_let_expr targets the FIRST template only; a cell in the second
    /// template is not reachable via get_let_expr.
    #[test]
    fn test_get_let_expr_uses_first_template_by_name() {
        let source = r#"
            structure Alpha { let a = 1.5 }
            structure Beta  { let b = 2.7 }
        "#;
        let module = compile_source(source);
        // Alpha is first — cell `a` should be found.
        let expr = super::get_let_expr(&module, "a");
        assert_eq!(expr.result_type, reify_core::Type::dimensionless_scalar());
    }

    /// get_let_expr with a cell name that only exists in the SECOND template
    /// should panic with "no value cell named", because the helper only looks
    /// inside the first template.
    #[test]
    #[should_panic(expected = "no value cell named")]
    fn test_get_let_expr_does_not_search_other_templates() {
        let source = r#"
            structure Alpha { let a = 1.5 }
            structure Beta  { let b = 2.7 }
        "#;
        let module = compile_source(source);
        // `b` is in Beta (second template), not Alpha (first) — must panic.
        super::get_let_expr(&module, "b");
    }

    /// get_let_expr should panic with "expected at least one template" when
    /// the module has no templates at all (empty module built via builder).
    #[test]
    #[should_panic(expected = "expected at least one template")]
    fn test_get_let_expr_panics_on_empty_templates() {
        use reify_core::ModulePath;
        let module =
            crate::builders::CompiledModuleBuilder::new(ModulePath::single("empty")).build();
        super::get_let_expr(&module, "anything");
    }

    /// get_let_expr (first-template convenience wrapper) resolves a defaulted
    /// `param` cell the same way it resolves a `let` binding. Together with
    /// `test_get_let_expr_in_resolves_defaulted_param_cell`, this pins the
    /// contract that these helpers are cell-KIND-agnostic: they key on
    /// `vc.id.member` and unwrap `default_expr`, so lets and defaulted params
    /// resolve identically.
    #[test]
    fn test_get_let_expr_resolves_defaulted_param_cell() {
        let source = "structure S {\n  param pi: Real = 1.5\n  let x = pi\n}";
        let module = compile_source(source);
        let expr = super::get_let_expr(&module, "pi");
        assert_real_literal(expr, 1.5);
    }

    // ── get_function_in ───────────────────────────────────────────────────

    const DOUBLE_TRIPLE_FNS: &str =
        "fn double(x: Real) -> Real { x + x }\nfn triple(x: Real) -> Real { x + x + x }";

    /// Looks up the second-declared fn, so a lookup that returns the first
    /// function regardless of name is observable.
    #[test]
    fn test_get_function_in_returns_named_function() {
        let module = compile_source_named(DOUBLE_TRIPLE_FNS, "fn_lookup");
        let f = super::get_function_in(&module, "triple");
        assert_eq!(f.name, "triple");
        assert_eq!(
            f.params,
            vec![("x".to_string(), reify_core::Type::dimensionless_scalar())]
        );
    }

    #[test]
    fn test_get_function_in_missing_panic_names_module_and_lists_functions() {
        let module = compile_source_named(DOUBLE_TRIPLE_FNS, "fn_lookup");
        let message = panic_message_of(|| {
            super::get_function_in(&module, "quadruple");
        });
        for expected in [
            "no function named 'quadruple'",
            "fn_lookup",
            "[\"double\", \"triple\"]",
        ] {
            assert!(
                message.contains(expected),
                "panic message should contain {expected:?}, got: {message}"
            );
        }
    }

    /// Reify compiles same-named fns with distinct param types cleanly, so a
    /// name-only lookup cannot pick one without silently pinning whichever
    /// overload happens to be declared first.
    #[test]
    fn test_get_function_in_panics_on_overloaded_name() {
        let source = "fn convert(x: Real) -> Real { x }\nfn convert(x: Int) -> Int { x }";
        let module = compile_source_named(source, "fn_lookup");
        assert_no_diagnostics(&module.diagnostics, "overloaded convert fixture");
        let message = panic_message_of(|| {
            super::get_function_in(&module, "convert");
        });
        let real_param = format!(
            "{:?}",
            ("x".to_string(), reify_core::Type::dimensionless_scalar())
        );
        let int_param = format!("{:?}", ("x".to_string(), reify_core::Type::Int));
        for expected in [
            "ambiguous function name 'convert'",
            "fn_lookup",
            "2 overloads",
            real_param.as_str(),
            int_param.as_str(),
        ] {
            assert!(
                message.contains(expected),
                "panic message should contain {expected:?}, got: {message}"
            );
        }
    }

    // ─── collect_value_ref_members unit tests ────────────────────────────────

    /// collect_value_ref_members: bare ValueRef returns the member name.
    #[test]
    fn test_collect_value_ref_members_bare_value_ref() {
        use reify_core::Type;
        use reify_ir::CompiledExpr;

        let expr = CompiledExpr::value_ref(crate::vcid("E", "a"), Type::dimensionless_scalar());
        let result = super::collect_value_ref_members(&expr);
        assert!(
            result.iter().any(|m| m == "a"),
            "expected \"a\" in result; got {:?}",
            result
        );
    }

    /// collect_value_ref_members: BinOp recursion collects refs from both branches.
    #[test]
    fn test_collect_value_ref_members_binop() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};

        let a = CompiledExpr::value_ref(crate::vcid("E", "a"), Type::dimensionless_scalar());
        let b = CompiledExpr::value_ref(crate::vcid("E", "b"), Type::dimensionless_scalar());
        let expr = CompiledExpr::binop(BinOp::Add, a, b, Type::dimensionless_scalar());
        let result = super::collect_value_ref_members(&expr);
        assert!(
            result.iter().any(|m| m == "a"),
            "expected \"a\" in result; got {:?}",
            result
        );
        assert!(
            result.iter().any(|m| m == "b"),
            "expected \"b\" in result; got {:?}",
            result
        );
    }

    /// collect_value_ref_members: UnOp recursion collects the operand's ref.
    #[test]
    fn test_collect_value_ref_members_unop() {
        use reify_core::Type;
        use reify_ir::{CompiledExpr, UnOp};

        let a = CompiledExpr::value_ref(crate::vcid("E", "a"), Type::dimensionless_scalar());
        let expr = CompiledExpr::unop(UnOp::Neg, a, Type::dimensionless_scalar());
        let result = super::collect_value_ref_members(&expr);
        assert!(
            result.iter().any(|m| m == "a"),
            "expected \"a\" in result; got {:?}",
            result
        );
    }

    /// collect_value_ref_members: ITEM-#3 regression guard — a ValueRef nested
    /// under OptionSome (a variant the old `_ => vec![]` arm silently dropped) is
    /// now collected because `CompiledExpr::walk` recurses into OptionSome.
    #[test]
    fn test_collect_value_ref_members_option_some_regression() {
        use reify_core::Type;
        use reify_ir::CompiledExpr;

        let a = CompiledExpr::value_ref(crate::vcid("E", "a"), Type::dimensionless_scalar());
        let expr = CompiledExpr::option_some(a, Type::dimensionless_scalar());
        let result = super::collect_value_ref_members(&expr);
        assert!(
            result.iter().any(|m| m == "a"),
            "expected \"a\" nested under OptionSome to be collected; got {:?}",
            result
        );
    }

    /// collect_value_ref_members: wrong-member guard — collecting member "a" must
    /// NOT report member "b" as present.  Locks in that the walk-backed superset
    /// collection (item-#3 fix) does not make `.iter().any(|m| m == required)` call
    /// sites falsely match a different member.
    #[test]
    fn test_collect_value_ref_members_no_false_positive() {
        use reify_core::Type;
        use reify_ir::CompiledExpr;

        let expr = CompiledExpr::value_ref(crate::vcid("E", "a"), Type::dimensionless_scalar());
        let result = super::collect_value_ref_members(&expr);
        assert!(
            !result.iter().any(|m| m == "b"),
            "did not expect \"b\" in result for a ValueRef with member \"a\"; got {:?}",
            result
        );
    }

    /// collect_value_ref_members: non-ValueRef leaves (Literal, OptionNone) yield
    /// an empty result — documents that only ValueRef nodes contribute members.
    #[test]
    fn test_collect_value_ref_members_empty_for_non_value_ref_leaves() {
        use reify_core::Type;
        use reify_ir::{CompiledExpr, Value};

        // A bare numeric literal has no ValueRef anywhere in its tree.
        let literal = CompiledExpr::literal(Value::Int(42), Type::Int);
        let result = super::collect_value_ref_members(&literal);
        assert!(
            result.is_empty(),
            "expected empty result for a Literal; got {:?}",
            result
        );

        // OptionNone likewise carries no ValueRef.
        let none = CompiledExpr::option_none(Type::dimensionless_scalar());
        let result_none = super::collect_value_ref_members(&none);
        assert!(
            result_none.is_empty(),
            "expected empty result for OptionNone; got {:?}",
            result_none
        );
    }
}
