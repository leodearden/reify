//! Parse and compile `.ri` source for tests, at the strictness each caller asks for.

use reify_compiler::TopologyTemplate;
use reify_core::{Diagnostic, DiagnosticCode, ModulePath, Severity};

use crate::diagnostics::collect_errors;

/// Parse `source` with the given `module_name` module path, asserting no parse errors.
///
/// # Panics
/// Panics if there are any parse errors.
#[track_caller]
fn parse_or_panic_named(source: &str, module_name: &str) -> reify_ast::ParsedModule {
    let parsed = reify_syntax::parse(source, ModulePath::single(module_name));
    assert!(
        parsed.errors.is_empty(),
        "parse errors: {:?}",
        parsed.errors
    );
    parsed
}

/// Parse `source` with the canonical `"test"` module path, asserting no parse errors.
///
/// # Panics
/// Panics if there are any parse errors.
#[track_caller]
fn parse_or_panic(source: &str) -> reify_ast::ParsedModule {
    parse_or_panic_named(source, "test")
}

/// Parse `source` with the canonical `"test"` module path AND pre-seed the
/// parser with stdlib enum names via [`reify_compiler::parse_with_stdlib`].
/// Used by the `_with_stdlib` helpers so prelude/stdlib enum references like
/// `CorrosionClass.C5` lower to `EnumAccess` rather than `MemberAccess`.
///
/// # Panics
/// Panics if there are any parse errors.
#[track_caller]
fn parse_with_stdlib_or_panic(source: &str) -> reify_ast::ParsedModule {
    let parsed = reify_compiler::parse_with_stdlib(source, ModulePath::single("test"));
    assert!(
        parsed.errors.is_empty(),
        "parse errors: {:?}",
        parsed.errors
    );
    parsed
}

/// Parse and compile `source` without asserting absence of compile errors.
/// Returns the compiled module with whatever diagnostics were produced.
///
/// Use this for tests that expect compilation errors/warnings. For tests
/// that expect clean compilation, use [`parse_and_compile`] instead.
///
/// # Panics
/// Panics if there are any parse errors (but NOT compile errors).
#[track_caller]
pub fn compile_source(source: &str) -> reify_compiler::CompiledModule {
    let parsed = parse_or_panic(source);
    reify_compiler::compile(&parsed)
}

/// Like [`compile_source`] but uses a custom `module_name` for the module path
/// instead of the default `"test"`.
///
/// Useful when diagnostic or debug output should show a descriptive module name
/// rather than the generic `"test"`.
///
/// # Panics
/// Panics if there are any parse errors (but NOT compile errors).
#[track_caller]
pub fn compile_source_named(source: &str, module_name: &str) -> reify_compiler::CompiledModule {
    let parsed = parse_or_panic_named(source, module_name);
    reify_compiler::compile(&parsed)
}

/// Like [`compile_source`] but compiled against `prelude`, the modules whose
/// `pub` declarations the consumer sees. The consumer module is `"test"`, so
/// name preludes with [`compile_source_named`].
///
/// # Panics
/// Panics if there are any parse errors (but NOT compile errors).
#[track_caller]
pub fn compile_source_with_prelude(
    source: &str,
    prelude: &[reify_compiler::CompiledModule],
) -> reify_compiler::CompiledModule {
    let parsed = parse_or_panic(source);
    reify_compiler::compile_with_prelude(&parsed, prelude)
}

/// Parse and compile `source` with stdlib, without asserting absence of compile errors.
///
/// Like [`compile_source`] but uses `reify_compiler::compile_with_stdlib` so that
/// stdlib types and traits are available during compilation, and routes the
/// parse step through `reify_compiler::parse_with_stdlib` so prelude-stdlib
/// enum names participate in `EnumAccess` disambiguation.
///
/// # Panics
/// Panics if there are any parse errors (but NOT compile errors).
#[track_caller]
pub fn compile_source_with_stdlib(source: &str) -> reify_compiler::CompiledModule {
    let parsed = parse_with_stdlib_or_panic(source);
    reify_compiler::compile_with_stdlib(&parsed)
}

/// Build the function table an `EvalContext` needs in order to evaluate a module
/// compiled by [`compile_source_with_stdlib`] the way PRODUCTION does.
///
/// # Why this exists
///
/// [`compile_source_with_stdlib`] returns a [`reify_compiler::CompiledModule`]
/// whose `.functions` is **user-source-only**. The compile pipeline pushes only
/// the module's own AST fns into `ctx.functions`
/// (`compile_builder/functions_phase.rs:79-92`); prelude fns arrive through a
/// *different* parameter and are flat-mapped into `ctx.resolution_functions`
/// only (`functions_phase.rs:101-105`, re-run at `traits_phase.rs:194-200`), and
/// `ctx.rs:201` (`functions: self.functions`) then drops that prelude table when
/// the `CompiledModule` is built.
///
/// So `EvalContext::new(&values, &module.functions)` evaluates against a table
/// in which **no stdlib `.ri` body is registered at all**. Every stdlib call
/// misses [`reify_expr::find_matching_compiled_function`] and falls to the
/// lookup-miss arm (`reify-expr/src/lib.rs:1625`), which returns `Value::Undef`.
/// A test written against that table can never observe a stdlib placeholder
/// body, so it cannot distinguish "the intercept fired" from "the intercept is
/// missing and the call simply evaluated to nothing".
///
/// Passing the slice this function returns instead restores the missing
/// competitor: the stdlib `.ri` bodies are registered and genuinely compete with
/// the reify-expr intercepts.
///
/// # Why the append is UNFILTERED
///
/// PRODUCTION evaluation dispatches through `reify_eval::DefEnv::function_table`,
/// which this crate's featureless surface cannot call (`reify-eval` is behind
/// the `eval-helpers` feature). That table binds ONE function per
/// `(name, param_types)` signature, first wins: the entry's own, then each
/// direct import's `pub` surface, then the prelude. A prelude fn a user fn
/// shadows is therefore absent from it, as it is from
/// [`reify_compiler::merge_prelude_functions`], the compile-time overload table.
///
/// This helper keeps the shadowed entry instead: user fns first, then the whole
/// prelude, unfiltered. That was reify-eval's own runtime shape until task
/// #5524 folded it into `DefEnv::function_table`. The two shapes are
/// dispatch-EQUIVALENT: dispatch is a first-match-wins linear scan, and user
/// functions stay FIRST, so a shadowed prelude entry is unreachable in either.
///
/// # Example
///
/// ```ignore
/// let module = compile_source_with_stdlib("structure S { let v = through(5mm) }");
/// let expr = get_let_expr(&module, "v");
/// let values = ValueMap::new();
/// let functions = prelude_backed_functions(&module);
/// let ctx = EvalContext::new(&values, &functions);
/// ```
pub fn prelude_backed_functions(
    module: &reify_compiler::CompiledModule,
) -> Vec<reify_ir::CompiledFunction> {
    // Flatten every stdlib module's functions, then append them after the
    // user fns unconditionally (see "Why the append is UNFILTERED").
    let prelude = reify_compiler::stdlib_loader::load_stdlib()
        .iter()
        .flat_map(|m| m.functions.iter().cloned());

    let mut merged = module.functions.clone();
    merged.extend(prelude);
    merged
}

/// Parse and compile `source` WITHOUT asserting absence of parse errors.
///
/// The compiler itself forwards each parse error as one `Severity::Error`
/// diagnostic ahead of the compile-layer diagnostics (`forward_parse_errors`,
/// reify-compiler `compile_builder/pre_pass.rs`). This helper adds nothing, so
/// the returned `diagnostics` are exactly what a production caller of
/// `reify_compiler::compile` sees, and a test may COUNT them. Pinned by
/// `crates/reify-test-support/tests/allow_parse_errors_helpers.rs`.
///
/// Use this for tests that exercise rejection now emitted at the *parse*
/// layer — e.g. out-of-range numeric literals, which task #4681 moved from a
/// compile-layer `!is_finite()` guard to a parse-layer range check. Unlike
/// [`compile_source`] (which calls `parse_or_panic` and aborts on any parse
/// error), this helper lets the test inspect the combined diagnostics via
/// `errors_only(&module)` exactly as it would for a compile-layer rejection.
///
/// Compilation still runs on whatever (possibly partial) AST the parser
/// produced, so downstream invariants like "the offending unit is NOT
/// registered" remain observable.
pub fn compile_source_allow_parse_errors(source: &str) -> reify_compiler::CompiledModule {
    reify_compiler::compile(&reify_syntax::parse(source, ModulePath::single("test")))
}

/// Like [`compile_source_allow_parse_errors`] but parses with the stdlib
/// prelude enum names pre-seeded and compiles with the full stdlib context
/// (mirrors [`compile_source_with_stdlib`]).
///
/// Same contract: the returned `diagnostics` are exactly what a production
/// caller of `reify_compiler::compile_with_stdlib` sees, each parse error
/// forwarded once by the compiler as a `Severity::Error`.
pub fn compile_source_with_stdlib_allow_parse_errors(
    source: &str,
) -> reify_compiler::CompiledModule {
    reify_compiler::compile_with_stdlib(&reify_compiler::parse_with_stdlib(
        source,
        ModulePath::single("test"),
    ))
}

/// Parse and compile `source`, then extract the first template.
/// Returns the template and the full list of diagnostics.
///
/// # Panics
/// Panics if there are parse errors or if the compiled module has no templates.
#[track_caller]
pub fn compile_first_template(source: &str) -> (TopologyTemplate, Vec<Diagnostic>) {
    let compiled = compile_source(source);
    let diagnostics = compiled.diagnostics;
    let template = compiled
        .templates
        .into_iter()
        .next()
        .expect("compile_first_template: no templates in compiled module");
    (template, diagnostics)
}

/// Parse and compile `source`, then extract the template with the given `name`.
/// Returns the template and the full list of diagnostics.
///
/// # Panics
/// Panics if there are parse errors or if no template with `name` is found.
#[track_caller]
pub fn compile_template(source: &str, name: &str) -> (TopologyTemplate, Vec<Diagnostic>) {
    let compiled = compile_source(source);
    let diagnostics = compiled.diagnostics;
    // let-else, not a closure: see tests/track_caller_panic_location.rs
    let Some(template) = compiled.templates.into_iter().find(|t| t.name == name) else {
        panic!("compile_template: template {:?} not found", name);
    };
    (template, diagnostics)
}

/// Parse `source`, assert no parse errors, compile, assert no compile errors.
/// Returns the compiled module ready for eval.
///
/// # Panics
/// Panics if there are any parse errors or error-severity compile diagnostics.
#[track_caller]
pub fn parse_and_compile(source: &str) -> reify_compiler::CompiledModule {
    let compiled = compile_source(source);
    let errors = collect_errors(&compiled.diagnostics);
    assert!(errors.is_empty(), "compile errors: {:?}", errors);
    compiled
}

/// Parse `source`, assert no parse errors, compile with stdlib, assert no compile errors.
/// Returns the compiled module ready for eval.
///
/// Identical to [`parse_and_compile`] except uses `reify_compiler::compile_with_stdlib`
/// so that stdlib types and traits are available during compilation, and routes
/// the parse step through `reify_compiler::parse_with_stdlib` (via
/// [`compile_source_with_stdlib`]) so prelude-stdlib enum names participate
/// in `EnumAccess` disambiguation.
///
/// # Panics
/// Panics if there are any parse errors or error-severity compile diagnostics.
#[track_caller]
pub fn parse_and_compile_with_stdlib(source: &str) -> reify_compiler::CompiledModule {
    let compiled = compile_source_with_stdlib(source);
    let errors = collect_errors(&compiled.diagnostics);
    assert!(errors.is_empty(), "compile errors: {:?}", errors);
    compiled
}

/// Parse `source`, compile, assert ≥1 Error-severity diagnostic is produced.
/// If `needle` is non-empty, also assert at least one error message contains it.
/// Returns the `CompiledModule` for optional further assertions.
///
/// # Panics
/// Panics if there are parse errors, if no compile errors are produced, or
/// if `needle` is non-empty and no error message contains it.
#[track_caller]
pub fn parse_compile_expect_err(source: &str, needle: &str) -> reify_compiler::CompiledModule {
    let compiled = compile_source(source);
    let errors = collect_errors(&compiled.diagnostics);
    assert!(!errors.is_empty(), "expected at least one compile error");
    if !needle.is_empty() {
        assert!(
            errors.iter().any(|d| d.message.contains(needle)),
            "expected error containing {:?}, got: {:?}",
            needle,
            errors
        );
    }
    compiled
}

/// Compile `source` — whose length-semantic argument(s) are deliberately
/// BARE — via the LENIENT [`compile_source`] (not [`parse_and_compile`],
/// which hard-asserts zero Error diagnostics and would panic before eval ever
/// ran), then assert that the resulting compile-layer diagnostics are exactly
/// what a bare length-semantic argument must produce: at least one Error, and
/// every Error carrying `DiagnosticCode::ArgTypeMismatch`.
///
/// `what` names the family under test in BOTH assertions' panic messages —
/// e.g. `"primitive/profile dimension"`, `"modify/sweep magnitude"`,
/// `"pattern spacing"`.
///
/// # Why both halves matter
///
/// 1. At least one compile-layer Error must be present, so a caller cannot
///    silently stop noticing if the compile-layer length slot regresses.
/// 2. `DiagnosticCode::ArgTypeMismatch` must be the ONLY Error-severity
///    compile diagnostic, so an unrelated compile Error cannot make a
///    caller's downstream "no op reached the kernel" assertion pass for the
///    wrong reason — compilation having broken, rather than a later eval gate
///    having dropped the op.
///
/// # Panics
/// Panics if no compile-layer Error diagnostic is produced, or if any
/// compile-layer Error diagnostic carries a code other than
/// `DiagnosticCode::ArgTypeMismatch`.
#[track_caller]
pub fn compile_expecting_only_arg_type_mismatch(
    source: &str,
    what: &str,
) -> reify_compiler::CompiledModule {
    let compiled = compile_source(source);
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        !errors.is_empty(),
        "a bare {what} must ALSO be rejected at compile time (ArgTypeMismatch), \
         not only at eval; got no Error diagnostics in: {:?}",
        compiled.diagnostics
    );
    assert!(
        errors
            .iter()
            .all(|d| d.code == Some(DiagnosticCode::ArgTypeMismatch)),
        "ArgTypeMismatch must be the ONLY compile Error for a bare {what}, else \
         this caller's \"no op reached the kernel\" assertion could pass because \
         compilation broke rather than because the eval gate dropped the op; \
         unexpected errors: {:?}",
        errors
            .iter()
            .filter(|d| d.code != Some(DiagnosticCode::ArgTypeMismatch))
            .collect::<Vec<_>>()
    );
    compiled
}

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
