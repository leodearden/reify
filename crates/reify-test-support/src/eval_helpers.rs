//! Build engines and run eval/check/build pipelines for tests; the whole module needs the
//! `eval-helpers` feature.

#[cfg(test)]
mod tests {
    use crate::compile::{compile_expecting_only_arg_type_mismatch, parse_and_compile};
    use crate::diagnostics::collect_errors;
    use crate::fixtures::{bare_fillet_source, bracket_source};
    use reify_core::{Diagnostic, DiagnosticCode, Severity};

    /// Build a `reify_eval::EvalResult` from the only two fields these unit
    /// tests ever vary. `EvalResult` derives no `Default`, so keeping its
    /// 5-field literal in exactly ONE place means a new field on the struct is
    /// a one-line fix here rather than an edit at every test site
    /// (task #5653 review).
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
    fn check_result(diagnostics: Vec<reify_core::Diagnostic>) -> reify_eval::CheckResult {
        reify_eval::CheckResult {
            values: reify_ir::ValueMap::new(),
            constraint_results: vec![],
            diagnostics,
            resolved_params: std::collections::HashMap::new(),
            structured_detail: vec![],
        }
    }

    /// cell_value: returns the `Value` for a present `(structure, member)` cell.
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

    /// assert_no_eval_errors should not panic when the result has no diagnostics.
    #[test]
    fn test_assert_no_eval_errors_passes_on_clean_result() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![]);
        super::assert_no_eval_errors(&result);
    }

    /// assert_no_eval_errors should panic (with message containing "eval errors")
    /// when the result contains at least one Error-severity diagnostic.
    #[test]
    #[should_panic(expected = "eval errors")]
    fn test_assert_no_eval_errors_panics_on_error_diagnostic() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![Diagnostic::error("something went wrong")]);
        super::assert_no_eval_errors(&result);
    }

    /// assert_no_check_errors should not panic when the CheckResult has no diagnostics.
    #[test]
    fn test_assert_no_check_errors_passes_on_clean_result() {
        let result = check_result(vec![]);
        super::assert_no_check_errors(&result);
    }

    /// assert_no_check_errors should panic (with message containing "check errors")
    /// when the CheckResult contains at least one Error-severity diagnostic.
    #[test]
    #[should_panic(expected = "check errors")]
    fn test_assert_no_check_errors_panics_on_error_diagnostic() {
        let result = check_result(vec![Diagnostic::error("something went wrong")]);
        super::assert_no_check_errors(&result);
    }

    /// assert_no_check_errors should not panic when the CheckResult has only warnings
    /// (no Error-severity diagnostics).
    #[test]
    fn test_assert_no_check_errors_passes_with_warnings_only() {
        let result = check_result(vec![Diagnostic::warning("just a warning")]);
        // Should not panic — warnings are not errors
        super::assert_no_check_errors(&result);
    }

    /// assert_no_eval_errors should not panic when the result has only warnings
    /// (no Error-severity diagnostics).
    #[test]
    fn test_assert_no_eval_errors_ignores_warnings() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![Diagnostic::warning("just a warning")]);
        // Should not panic — warnings are not errors
        super::assert_no_eval_errors(&result);
    }

    /// assert_eval_clean should not panic when the result has no diagnostics.
    #[test]
    fn test_assert_eval_clean_passes_on_empty_result() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![]);
        super::assert_eval_clean(&result);
    }

    /// assert_eval_clean should panic when the result has a Warning diagnostic —
    /// it is stricter than assert_no_eval_errors.
    #[test]
    #[should_panic(expected = "expected no diagnostics")]
    fn test_assert_eval_clean_panics_on_warning() {
        use reify_ir::ValueMap;
        let result = eval_result(ValueMap::new(), vec![Diagnostic::warning("just a warning")]);
        super::assert_eval_clean(&result);
    }

    #[test]
    fn test_eval_source() {
        let result = super::eval_source(bracket_source());
        assert!(
            !result.values.is_empty(),
            "eval_source should produce non-empty values for bracket source"
        );
    }

    #[test]
    fn test_check_source() {
        let result = super::check_source(bracket_source());
        assert!(
            !result.constraint_results.is_empty(),
            "check_source should produce non-empty constraint_results for bracket source"
        );
    }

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

    #[test]
    fn test_make_engine() {
        // Use a simple non-geometry source to avoid coupling to bracket fixture shape.
        let source = "structure S { param x: Length = 42mm }";
        let compiled = parse_and_compile(source);
        let mut engine = super::make_engine();
        let result = engine.eval(&compiled);
        assert!(
            !result.values.is_empty(),
            "engine.eval should produce non-empty values"
        );
    }

    #[test]
    fn test_make_simple_engine() {
        use reify_ir::Satisfaction;
        let compiled = parse_and_compile(bracket_source());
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

    #[test]
    fn test_make_engine_with_mock_kernel_surfaces_the_mock_kernels_canned_mesh() {
        let compiled =
            parse_and_compile(r#"structure def OneBox { let body = box(10mm, 10mm, 10mm) }"#);
        let result = super::make_engine_with_mock_kernel().tessellate_realizations(&compiled);
        let errors = collect_errors(&result.diagnostics);
        assert!(
            errors.is_empty(),
            "tessellating a dimensioned box must produce zero Error diagnostics; got: {errors:?}"
        );
        assert!(
            !result.meshes.is_empty(),
            "an engine with a geometry kernel must surface the `body` mesh; got none (a kernel-less engine returns empty meshes)"
        );
        let canned = crate::mesh_aabb(&crate::mocks::minimal_valid_mesh(true));
        for surface in &result.meshes {
            assert_eq!(
                crate::mesh_aabb(&surface.mesh),
                canned,
                "surface {} must carry MockGeometryKernel's canned tetrahedron",
                surface.entity_path
            );
        }
    }

    /// Negative test: a constraint that is definitively false should produce
    /// `Satisfaction::Violated` under `SimpleConstraintChecker`, differentiating
    /// it from `MockConstraintChecker` (which only tracks, never really evaluates).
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

    #[test]
    #[should_panic(expected = "parse errors")]
    fn test_eval_source_panics_on_invalid_source() {
        super::eval_source("not valid {");
    }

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
    #[test]
    fn test_build_against_mock_kernel_returns_build_diagnostics_and_the_emitted_ops() {
        let (diagnostics, ops) = super::build_against_mock_kernel(parse_and_compile(
            r#"structure def OneBox { let body = box(10mm, 10mm, 10mm) }"#,
        ));

        let errors = collect_errors(&diagnostics);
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
    /// [`compile_expecting_only_arg_type_mismatch`], slot 1 carries the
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
    #[test]
    fn test_build_against_mock_kernel_returns_eval_layer_diagnostics_not_compile_layer_ones() {
        let (diagnostics, _ops) =
            super::build_against_mock_kernel(compile_expecting_only_arg_type_mismatch(
                bare_fillet_source(),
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
