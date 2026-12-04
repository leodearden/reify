//! Parse and compile `.ri` source for tests, at the strictness each caller asks for.

#[cfg(test)]
mod tests {
    use crate::fixtures::{bare_fillet_source, bracket_source};
    use crate::panic_capture::panic_message_of;
    use reify_core::{DiagnosticCode, Severity};

    #[test]
    fn test_compile_source_valid() {
        let compiled = super::compile_source(bracket_source());
        assert!(
            !compiled.templates.is_empty(),
            "compile_source should produce at least one template for bracket source"
        );
    }

    #[test]
    fn test_compile_source_with_errors() {
        // Source with an undefined reference — compile_source should NOT panic,
        // instead it returns the module WITH error diagnostics.
        let source = r#"structure Bad {
            let x = unknown_variable
        }"#;
        let compiled = super::compile_source(source);
        let errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            !errors.is_empty(),
            "compile_source with invalid source should produce error diagnostics"
        );
    }

    #[test]
    fn test_compile_source_with_stdlib() {
        // Source referencing stdlib trait MaterialSpec — should compile without errors
        // only when stdlib is loaded.
        let source = r#"structure Steel : MaterialSpec {
            param density : Density = 7850kg/m^3
            param name: String = "Steel"
        }"#;
        let compiled = super::compile_source_with_stdlib(source);
        let errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "compile_source_with_stdlib should compile stdlib-dependent source without errors: {:?}",
            errors
        );
    }

    /// Task 2525: `compile_source_with_stdlib` must route the parse step
    /// through `reify_compiler::parse_with_stdlib` so that prelude/stdlib
    /// enum names participate in the parser's `EnumAccess` disambiguation
    /// pass.  A source referencing `CorrosionClass.C5` WITHOUT an inline
    /// `enum CorrosionClass` declaration must therefore compile cleanly.
    ///
    /// Fails today (the helper still uses the prelude-blind `parse`); pins
    /// the contract that step-8 wires the helper through `parse_with_stdlib`.
    #[test]
    fn compile_source_with_stdlib_resolves_prelude_enum_access() {
        let source = r#"structure def CorrTest : CorrosionResistant {
            param density : Density = 7850kg/m^3
            param name : String = "test_steel"
            param corrosion_class : CorrosionClass = CorrosionClass.C5
        }"#;

        let compiled = super::compile_source_with_stdlib(source);
        let errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "compile_source_with_stdlib should resolve CorrosionClass.C5 against the stdlib prelude (no inline redecl), got errors: {:?}",
            errors
        );
    }

    #[test]
    fn test_compile_first_template() {
        let (template, diagnostics) = super::compile_first_template(bracket_source());
        assert_eq!(template.name, "Bracket", "first template should be Bracket");
        let errors: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(errors.is_empty(), "unexpected errors: {:?}", errors);
    }

    #[test]
    fn test_compile_template_by_name() {
        let source = r#"
            structure Alpha { param x: Length = 1mm }
            structure Beta { param y: Length = 2mm }
        "#;
        let (template, _diags) = super::compile_template(source, "Beta");
        assert_eq!(template.name, "Beta", "should extract template named Beta");
    }

    #[test]
    #[should_panic(expected = "not found")]
    fn test_compile_template_panics_on_missing_name() {
        super::compile_template(bracket_source(), "NonExistent");
    }

    #[test]
    fn test_parse_compile_expect_err_detects_error() {
        // Source with an undefined reference should produce a compile error.
        let source = r#"structure Bad {
            let x = unknown_variable
        }"#;
        // Should not panic — the function expects errors.
        let _compiled = super::parse_compile_expect_err(source, "");
    }

    #[test]
    fn test_parse_compile_expect_err_needle_match() {
        // Use a controlled needle that matches a specific known error message.
        let source = r#"structure Bad {
            let x = totally_undefined_name
        }"#;
        let _compiled = super::parse_compile_expect_err(source, "totally_undefined_name");
    }

    #[test]
    fn test_parse_and_compile_with_stdlib() {
        // Use a simple source that requires stdlib (MaterialSpec trait) without
        // coupling to specific stdlib field values or shape details.
        let source = r#"structure S : MaterialSpec {
            param density : Density = 1kg/m^3
            param name: String = "S"
        }"#;
        // parse_and_compile_with_stdlib panics on errors, so reaching here means success.
        let compiled = super::parse_and_compile_with_stdlib(source);
        assert!(
            !compiled.templates.is_empty(),
            "should produce at least one template"
        );
    }

    #[test]
    fn test_parse_and_compile_valid() {
        let compiled = super::parse_and_compile(bracket_source());
        let errors = crate::diagnostics::collect_errors(&compiled.diagnostics);
        assert!(errors.is_empty(), "unexpected compile errors: {:?}", errors);
        assert!(
            !compiled.templates.is_empty(),
            "bracket source should produce at least one template"
        );
    }

    // ── compile_expecting_only_arg_type_mismatch ──────────────────────────

    /// [`crate::fixtures::bare_fillet_source`] with a SECOND, unrelated compile
    /// Error added inside the SAME structure. Measured: TWO Error diagnostics — `ArgTypeMismatch`
    /// AND `UnresolvedName` — because compilation does not abort on the first
    /// error. The MIX is what discriminates the helper's `all` from an `any`;
    /// an unrelated-error-ONLY source panics under both and would prove nothing.
    const BARE_FILLET_PLUS_UNRELATED_ERROR_SRC: &str = r#"
        structure def BareFilletAndStray {
            let body = fillet(box(10mm, 10mm, 10mm), 1)
            let stray = totally_undefined_name
        }
        "#;

    /// compile_expecting_only_arg_type_mismatch: a source whose sole compile
    /// Error is the `ArgTypeMismatch` does not panic, AND the module comes back
    /// with its diagnostics INTACT.
    ///
    /// The returned-unchanged half is part of the contract: a caller inspects
    /// the module it got back rather than recompiling, so a helper that
    /// swallowed the diagnostics it had just asserted on — or re-ran the STRICT
    /// path — would break that caller while still passing its own assertions.
    #[test]
    fn test_compile_expecting_only_arg_type_mismatch_returns_the_lenient_module() {
        let compiled = super::compile_expecting_only_arg_type_mismatch(
            bare_fillet_source(),
            "modify/sweep magnitude",
        );

        let errors = crate::diagnostics::collect_errors(&compiled.diagnostics);
        assert_eq!(
            errors.len(),
            1,
            "the helper must hand back compile_source's output unchanged, diagnostics \
             and all; got: {errors:?}"
        );
        assert_eq!(
            errors[0].code,
            Some(DiagnosticCode::ArgTypeMismatch),
            "the surviving Error must be the COMPILE-layer ArgTypeMismatch; got: {:?}",
            errors[0]
        );
    }

    /// compile_expecting_only_arg_type_mismatch: PANIC ARM 1 — a source with no
    /// Error diagnostic at all (what a regressed compile-layer length slot would
    /// look like) panics, and the panic interpolates the caller's `what` noun
    /// verbatim. That interpolation is the only behavioural claim `what` makes,
    /// and it is what lets a failure name the family under test rather than
    /// only the shared helper.
    #[test]
    fn test_compile_expecting_only_arg_type_mismatch_panics_when_no_compile_error() {
        let message = panic_message_of(|| {
            super::compile_expecting_only_arg_type_mismatch(bracket_source(), "pattern spacing");
        });

        assert!(
            message.contains("a bare pattern spacing"),
            "the panic must interpolate the caller's `what` noun verbatim; got: {message}"
        );
        assert!(
            message.contains("got no Error diagnostics"),
            "the panic must say WHICH arm fired — no compile Error at all, as distinct \
             from the wrong one; got: {message}"
        );
    }

    /// compile_expecting_only_arg_type_mismatch: PANIC ARM 2 — an
    /// `ArgTypeMismatch` accompanied by a SECOND, unrelated compile Error
    /// panics, and the panic names both the intruder and the family.
    ///
    /// Driven by the MIXED source deliberately. Weaken the helper's second
    /// assertion from `all` to `any` and it would ACCEPT this module, at which
    /// point a caller's "no op reached the kernel" assertion starts
    /// passing VACUOUSLY — the op absent because compilation broke, not because
    /// the eval gate dropped it. That silent-vacuity failure is the whole
    /// reason the assertion exists, and only a mixed fixture can see it.
    #[test]
    fn test_compile_expecting_only_arg_type_mismatch_panics_on_a_second_unrelated_error() {
        let message = panic_message_of(|| {
            super::compile_expecting_only_arg_type_mismatch(
                BARE_FILLET_PLUS_UNRELATED_ERROR_SRC,
                "pattern spacing",
            );
        });

        assert!(
            message.contains("ONLY compile Error"),
            "the panic must say WHICH arm fired — a second Error alongside the expected \
             ArgTypeMismatch; got: {message}"
        );
        assert!(
            message.contains("UnresolvedName"),
            "the panic must NAME the unexpected error rather than merely report that one \
             exists, or the reader cannot tell what broke compilation; got: {message}"
        );
        assert!(
            message.contains("a bare pattern spacing"),
            "BOTH arms must interpolate the caller's `what` noun — a family-agnostic \
             arm reports only that SOMETHING has a second compile Error; got: {message}"
        );
    }
}
