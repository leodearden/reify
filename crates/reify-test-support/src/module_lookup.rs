//! Look up declarations in compiled output by name: value cells, default exprs,
//! functions, and the value refs an expression reads.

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
