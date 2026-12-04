//! Pragma compilation tests.
//!
//! Tests for compiling `#name` and `#name(args)` pragmas at module and block level.

use reify_core::Severity;
use reify_test_support::{
    compile_source, compile_source_with_stdlib, errors_only, steel_elastic_source, warnings_only,
};

/// Helper: filter warnings whose message contains the given substring.
fn pragma_warnings<'a>(
    module: &'a reify_compiler::CompiledModule,
    substr: &str,
) -> Vec<&'a reify_core::Diagnostic> {
    warnings_only(module)
        .into_iter()
        .filter(|d| d.message.contains(substr))
        .collect()
}

// ── Step 3: CompiledModule.pragmas stores all module-level pragmas ────────────

/// Module-level pragmas are stored on CompiledModule.pragmas with correct names/args.
#[test]
fn module_pragmas_stored_on_compiled_module() {
    // `#version(0.1)` chosen because it is the supported-version happy path
    // (silent — no errors or warnings). Earlier this fixture used `#version(1)`,
    // but task 2305 made `#version` semantic: with integer-valued Number support
    // (so `0.0` parses as `(0, 0)`), `#version(1)` parses as `(1, 0)` which is
    // too-new and would raise an error.
    let module =
        compile_source("#precision(value=64)\n#version(0.1)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );

    // Should have stored both pragmas
    assert_eq!(
        module.pragmas.len(),
        2,
        "expected 2 pragmas, got {}: {:?}",
        module.pragmas.len(),
        module.pragmas
    );

    let precision = module.pragmas.iter().find(|p| p.name == "precision");
    assert!(
        precision.is_some(),
        "#precision pragma not found in module.pragmas"
    );
    let precision = precision.unwrap();
    assert_eq!(precision.args.len(), 1, "expected 1 arg on #precision");
    match &precision.args[0] {
        reify_ast::PragmaArg::KeyValue { key, value } => {
            assert_eq!(key, "value");
            assert_eq!(value, &reify_ast::PragmaValue::Number(64.0));
        }
        other => panic!("expected KeyValue arg on #precision, got: {:?}", other),
    }

    let version = module.pragmas.iter().find(|p| p.name == "version");
    assert!(
        version.is_some(),
        "#version pragma not found in module.pragmas"
    );
    let version = version.unwrap();
    assert_eq!(version.args.len(), 1, "expected 1 arg on #version");
    match &version.args[0] {
        reify_ast::PragmaArg::Bare(reify_ast::PragmaValue::Number(n)) => {
            assert_eq!(n, &0.1_f64, "expected version 0.1, got {n}");
        }
        other => panic!("expected Bare(Number) arg on #version, got: {:?}", other),
    }
}

// ── Step 5: #no_prelude suppresses stdlib ─────────────────────────────────────

/// With #no_prelude and no stdlib-specific names, compilation should succeed.
#[test]
fn no_prelude_simple_structure_compiles_clean() {
    let module = compile_source_with_stdlib("#no_prelude\nstructure S { param x : Real = 1.0 }");
    let errs = errors_only(&module);
    assert!(
        errs.is_empty(),
        "expected no errors for simple #no_prelude structure, got: {:?}",
        errs
    );
}

/// With #no_prelude, stdlib-only units like `km` should NOT be resolved — expect errors.
/// `km` is only in the stdlib prelude (not in the hardcoded unit_to_scalar fallback),
/// so suppressing the prelude must cause an "unknown unit" error.
#[test]
fn no_prelude_suppresses_stdlib_units() {
    let module = compile_source_with_stdlib("#no_prelude\nstructure S { param x : Length = 10km }");
    let errs = errors_only(&module);
    assert!(
        !errs.is_empty(),
        "expected errors when using stdlib-only unit `km` with #no_prelude, but got none"
    );
}

/// Without #no_prelude, stdlib-only units like `km` should resolve cleanly.
#[test]
fn without_no_prelude_stdlib_units_resolve() {
    let module = compile_source_with_stdlib("structure S { param x : Length = 10km }");
    let errs = errors_only(&module);
    assert!(
        errs.is_empty(),
        "expected no errors when using stdlib unit `km` without #no_prelude, got: {:?}",
        errs
    );
}

/// Without #no_prelude, stdlib traits (e.g. `Elastic`) should resolve cleanly.
///
/// Positive regression test: pins that the prelude IS merged into user modules
/// when `#no_prelude` is absent. Stronger than `without_no_prelude_stdlib_units_resolve`
/// (unit resolution) — trait visibility is the most direct signal that the full
/// prelude is applied.
///
/// Unique coverage vs `compile_with_prelude_makes_traits_visible` in
/// stdlib_loader_tests.rs: that test exercises the lower-level
/// `compile_with_prelude()` API directly. This test would catch a regression
/// where `compile_source_with_stdlib` stops merging the prelude (e.g. a bug in
/// the stdlib entrypoint) even though the lower-level `compile_with_prelude`
/// still works correctly — the actual scenario that real user code hits.
#[test]
fn without_no_prelude_stdlib_traits_resolve() {
    let source = steel_elastic_source();
    let module = compile_source_with_stdlib(source);

    // (a) No compile errors — Elastic trait resolved from prelude.
    let errs = errors_only(&module);
    assert!(
        errs.is_empty(),
        "expected no errors when compiling Elastic-conforming Steel without #no_prelude, \
         got: {:?}",
        errs
    );

    // (b) Trait bound is recorded — Elastic is visible during compilation.
    let template = module
        .templates
        .first()
        .expect("expected at least 1 template (Steel)");
    assert!(
        template.trait_bounds.contains(&"Elastic".to_string()),
        "Steel should have 'Elastic' in trait_bounds (proving prelude trait resolution), \
         got: {:?}",
        template.trait_bounds
    );
}

// ── Step 1: module-level unknown pragma warnings ─────────────────────────────

/// Unknown module-level pragma `#optimize` should emit an "unknown pragma" warning.
#[test]
fn unknown_module_pragma_emits_warning() {
    let module = compile_source("#optimize\nstructure S { param x : Real }");
    let warns = pragma_warnings(&module, "unknown pragma");
    assert!(
        !warns.is_empty(),
        "expected an 'unknown pragma' warning for #optimize, got none; all warnings: {:?}",
        warnings_only(&module)
    );
    assert!(
        warns.iter().any(|d| d.message.contains("optimize")),
        "warning should mention 'optimize', got: {:?}",
        warns
    );
}

/// Known module-level pragma `#precision` should NOT emit an unknown-pragma warning.
#[test]
fn known_module_pragma_no_warning() {
    let module = compile_source("#precision(value=64)\nstructure S { param x : Real }");
    let warns = pragma_warnings(&module, "unknown pragma");
    assert!(
        warns.is_empty(),
        "expected no 'unknown pragma' warning for #precision, got: {:?}",
        warns
    );
}

// ── Task 2926: #deterministic module-level pragma ─────────────────────────────

/// `#deterministic` is a recognized module-level pragma and must NOT emit an
/// "unknown pragma" warning. Mirrors `known_module_pragma_no_warning` (#precision).
///
/// Fails on current main: "deterministic" is not in `MODULE_ONLY_PRAGMAS`, so
/// the `validate_module_pragmas` pre-pass emits "unknown pragma #deterministic".
/// GREENed by adding "deterministic" to `MODULE_ONLY_PRAGMAS` (step-6).
#[test]
fn deterministic_module_pragma_no_unknown_warning() {
    let module = compile_source("#deterministic\nstructure S { param x : Real }");
    let warns = pragma_warnings(&module, "unknown pragma");
    assert!(
        warns.is_empty(),
        "expected no 'unknown pragma' warning for #deterministic, got: {:?}",
        warns
    );
}

/// `#deterministic` lowers to module scope: a module with the pragma has
/// `module.deterministic == true`. Mirrors `module_pragmas_stored_on_compiled_module`.
///
/// Fails to COMPILE on current main because the `deterministic` field does not
/// exist on `CompiledModule` yet. GREENed by step-8.
#[test]
fn deterministic_pragma_sets_module_flag() {
    let module = compile_source("#deterministic\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.deterministic,
        "expected module.deterministic == true after #deterministic, got false"
    );
}

/// Absent `#deterministic` leaves `module.deterministic == false` (the default).
/// Mirrors `version_pragma_absent_keeps_declared_version_none`.
#[test]
fn deterministic_pragma_absent_keeps_module_flag_false() {
    let module = compile_source("structure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        !module.deterministic,
        "expected module.deterministic == false when no #deterministic pragma, got true"
    );
}

/// Two `#deterministic` pragmas: first wins (flag stays true) and the second
/// emits exactly one "subsequent / ignored / first wins" warning. Mirrors
/// `multiple_module_level_precision_pragmas_first_wins`.
#[test]
fn multiple_deterministic_pragmas_first_wins() {
    let module = compile_source("#deterministic\n#deterministic\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.deterministic,
        "expected module.deterministic == true (first wins) for duplicate #deterministic"
    );

    // Exactly one warning, mentioning #deterministic, with first-wins/ignored wording.
    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            let m = d.message.to_lowercase();
            m.contains("deterministic")
                && (m.contains("ignored") || m.contains("first wins") || m.contains("subsequent"))
        })
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 'subsequent #deterministic' warning, got {}: {:?}",
        warns.len(),
        warns
    );
}

// ── Step 9: trait-level and purpose-level pragmas propagated ─────────────────

/// Block-level pragma on a trait body is propagated to CompiledTrait.pragmas.
#[test]
fn trait_pragma_propagated_to_compiled_trait() {
    let module = compile_source("trait T { #precision(bits=32) param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(module.trait_defs.len(), 1, "expected 1 trait");
    let trait_def = &module.trait_defs[0];
    assert_eq!(
        trait_def.pragmas.len(),
        1,
        "expected 1 pragma on trait, got {}: {:?}",
        trait_def.pragmas.len(),
        trait_def.pragmas
    );
    let precision = &trait_def.pragmas[0];
    assert_eq!(
        precision.name, "precision",
        "expected pragma name 'precision'"
    );
    assert_eq!(precision.args.len(), 1, "expected 1 arg on #precision");
    match &precision.args[0] {
        reify_ast::PragmaArg::KeyValue { key, value } => {
            assert_eq!(key, "bits");
            assert_eq!(value, &reify_ast::PragmaValue::Number(32.0));
        }
        other => panic!("expected KeyValue arg on #precision, got: {:?}", other),
    }
}

/// Block-level pragma on a purpose body is propagated to CompiledPurpose.pragmas.
#[test]
fn purpose_pragma_propagated_to_compiled_purpose() {
    let source = r#"
        structure S { param x : Real = 0.0 }
        purpose p(s : Structure) {
            #solver(method="gradient")
            constraint 1 > 0
        }
    "#;
    let module = compile_source(source);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(module.compiled_purposes.len(), 1, "expected 1 purpose");
    let purpose = &module.compiled_purposes[0];
    assert_eq!(
        purpose.pragmas.len(),
        1,
        "expected 1 pragma on purpose, got {}: {:?}",
        purpose.pragmas.len(),
        purpose.pragmas
    );
    let solver = &purpose.pragmas[0];
    assert_eq!(solver.name, "solver", "expected pragma name 'solver'");
    assert_eq!(solver.args.len(), 1, "expected 1 arg on #solver");
    match &solver.args[0] {
        reify_ast::PragmaArg::KeyValue { key, value } => {
            assert_eq!(key, "method");
            assert_eq!(
                value,
                &reify_ast::PragmaValue::String("gradient".to_string())
            );
        }
        other => panic!("expected KeyValue arg on #solver, got: {:?}", other),
    }
}

// ── Step 7: entity-level pragmas propagated to TopologyTemplate ───────────────

/// Block-level pragma on a structure body is propagated to TopologyTemplate.pragmas.
#[test]
fn structure_pragma_propagated_to_topology_template() {
    let module = compile_source(r#"structure S { #solver(backend="ipopt") param x : Real }"#);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(module.templates.len(), 1, "expected 1 template");
    let template = &module.templates[0];
    assert_eq!(
        template.pragmas.len(),
        1,
        "expected 1 pragma on template, got {}: {:?}",
        template.pragmas.len(),
        template.pragmas
    );
    let solver = &template.pragmas[0];
    assert_eq!(solver.name, "solver", "expected pragma name 'solver'");
    assert_eq!(solver.args.len(), 1, "expected 1 arg on #solver");
    match &solver.args[0] {
        reify_ast::PragmaArg::KeyValue { key, value } => {
            assert_eq!(key, "backend");
            assert_eq!(value, &reify_ast::PragmaValue::String("ipopt".to_string()));
        }
        other => panic!("expected KeyValue arg on #solver, got: {:?}", other),
    }
}

// ── Step 11: block-level unknown pragma warnings ──────────────────────────────

/// Unknown pragma `#turbo` inside a structure body should emit a warning.
#[test]
fn unknown_structure_pragma_emits_warning() {
    let module = compile_source(r#"structure S { #turbo param x : Real }"#);
    let warns = pragma_warnings(&module, "unknown pragma");
    assert!(
        !warns.is_empty(),
        "expected an 'unknown pragma' warning for #turbo on structure, got none; all warnings: {:?}",
        warnings_only(&module)
    );
    assert!(
        warns.iter().any(|d| d.message.contains("turbo")),
        "warning should mention 'turbo', got: {:?}",
        warns
    );
}

/// Unknown pragma `#fast` inside a trait body should emit a warning.
#[test]
fn unknown_trait_pragma_emits_warning() {
    let module = compile_source(r#"trait T { #fast param x : Real }"#);
    let warns = pragma_warnings(&module, "unknown pragma");
    assert!(
        !warns.is_empty(),
        "expected an 'unknown pragma' warning for #fast on trait, got none; all warnings: {:?}",
        warnings_only(&module)
    );
    assert!(
        warns.iter().any(|d| d.message.contains("fast")),
        "warning should mention 'fast', got: {:?}",
        warns
    );
}

/// Unknown pragma `#accel` inside a purpose body should emit a warning.
#[test]
fn unknown_purpose_pragma_emits_warning() {
    let module = compile_source(
        r#"
        structure S { param x : Real = 0.0 }
        purpose p(s : Structure) {
            #accel
            constraint 1 > 0
        }
        "#,
    );
    let warns = pragma_warnings(&module, "unknown pragma");
    assert!(
        !warns.is_empty(),
        "expected an 'unknown pragma' warning for #accel on purpose, got none; all warnings: {:?}",
        warnings_only(&module)
    );
    assert!(
        warns.iter().any(|d| d.message.contains("accel")),
        "warning should mention 'accel', got: {:?}",
        warns
    );
}

/// Known block pragma `#precision` on a structure should NOT emit an unknown-pragma warning.
#[test]
fn known_block_pragma_precision_no_warning_on_structure() {
    let module = compile_source(r#"structure S { #precision(bits=64) param x : Real }"#);
    let warns = pragma_warnings(&module, "unknown pragma");
    assert!(
        warns.is_empty(),
        "expected no 'unknown pragma' warning for #precision on structure, got: {:?}",
        warns
    );
}

/// Known block pragma `#solver` on a trait should NOT emit an unknown-pragma warning.
#[test]
fn known_block_pragma_solver_no_warning_on_trait() {
    let module = compile_source(r#"trait T { #solver(backend="ipopt") param x : Real }"#);
    let warns = pragma_warnings(&module, "unknown pragma");
    assert!(
        warns.is_empty(),
        "expected no 'unknown pragma' warning for #solver on trait, got: {:?}",
        warns
    );
}

// ── Step A: context-aware module-only pragma warning ─────────────────────────

/// Module-only pragma `#no_prelude` on a structure block should emit a
/// "only valid at module level" warning, not the generic "unknown pragma" one.
///
/// The new assertion `pragma_warnings(&module, "unknown pragma").is_empty()` pins
/// the absence of the legacy generic warning so a regression that emits both
/// (module-only + unknown-pragma), or reverts the classify_pragma split in
/// annotations.rs back to a single generic-unknown branch, would fail here.
/// Contract: `#no_prelude` on a block emits *exactly* the module-only warning —
/// neither less nor more.
#[test]
fn no_prelude_on_structure_emits_module_only_warning() {
    let module = compile_source(r#"structure S { #no_prelude param x : Real }"#);
    let warns = pragma_warnings(&module, "no_prelude");
    assert!(
        !warns.is_empty(),
        "expected a warning for #no_prelude on structure, got none; all warnings: {:?}",
        warnings_only(&module)
    );
    assert!(
        warns
            .iter()
            .any(|d| d.message.contains("only valid at module level")),
        "expected warning to mention 'only valid at module level', got: {:?}",
        warns
    );
    assert!(
        pragma_warnings(&module, "unknown pragma").is_empty(),
        "expected no legacy 'unknown pragma' warning for #no_prelude on a block, got: {:?}",
        pragma_warnings(&module, "unknown pragma")
    );
}

/// Known block pragma `#kernel` on a purpose should NOT emit an unknown-pragma warning.
#[test]
fn known_block_pragma_kernel_no_warning_on_purpose() {
    let module = compile_source(
        r#"
        structure S { param x : Real = 0.0 }
        purpose p(s : Structure) {
            #kernel(name="my_kernel")
            constraint 1 > 0
        }
        "#,
    );
    let warns = pragma_warnings(&module, "unknown pragma");
    assert!(
        warns.is_empty(),
        "expected no 'unknown pragma' warning for #kernel on purpose, got: {:?}",
        warns
    );
}

// ── Step B: module pragma contributes to content_hash ────────────────────────

/// Changing a module-level pragma value must produce a different content_hash,
/// and compiling the same source twice must produce an identical hash (determinism).
///
/// Fails on current main: `compute_module_hash` does not include `parsed.pragmas`,
/// so two sources differing only in `#precision(value=...)` produce identical hashes.
#[test]
fn module_pragma_change_changes_module_content_hash() {
    let path = reify_core::ModulePath::single("m");

    let source_a = "#precision(value=32)\nstructure S { param x : Real }";
    let parsed_a = reify_syntax::parse(source_a, path.clone());
    assert!(
        parsed_a.errors.is_empty(),
        "parse errors in a: {:?}",
        parsed_a.errors
    );
    let compiled_a = reify_compiler::compile(&parsed_a);

    let source_b = "#precision(value=64)\nstructure S { param x : Real }";
    let parsed_b = reify_syntax::parse(source_b, path.clone());
    assert!(
        parsed_b.errors.is_empty(),
        "parse errors in b: {:?}",
        parsed_b.errors
    );
    let compiled_b = reify_compiler::compile(&parsed_b);

    assert_ne!(
        compiled_a.content_hash, compiled_b.content_hash,
        "sources differing only in module-level pragma should produce different content_hashes"
    );

    // Determinism: compiling the same source twice yields the same hash.
    let parsed_a2 = reify_syntax::parse(source_a, path.clone());
    let compiled_a2 = reify_compiler::compile(&parsed_a2);
    assert_eq!(
        compiled_a.content_hash, compiled_a2.content_hash,
        "same source compiled twice should produce identical content_hashes"
    );
}

/// Changing a block-level pragma value must produce a different content_hash,
/// and compiling the same source twice must produce an identical hash (determinism).
///
/// This exercises a different path than `module_pragma_change_changes_module_content_hash`:
/// block-level pragmas are stored on `TopologyTemplate.pragmas` (via entity.rs:1772
/// `pragmas: structure.pragmas.to_vec()`), and the template's `content_hash` is
/// computed in the `let content_hash = { ... }` block in entity.rs. The module hash
/// incorporates templates via `ctx.templates.iter().map(|t| t.content_hash)` (hash.rs:27),
/// so block-level pragma changes must propagate: template.content_hash → module.content_hash.
///
/// Pins the block-level pragma → template.content_hash → module.content_hash propagation
/// chain now implemented in entity.rs (pragma folding in the `let content_hash = { ... }` block,
/// entity.rs:1530-1543). This is a passing regression guard — not a known-failing test.
#[test]
fn block_pragma_change_changes_module_content_hash() {
    let path = reify_core::ModulePath::single("m");

    let source_a = "structure S { #precision(bits=32) param x : Real }";
    let parsed_a = reify_syntax::parse(source_a, path.clone());
    assert!(
        parsed_a.errors.is_empty(),
        "parse errors in a: {:?}",
        parsed_a.errors
    );
    let compiled_a = reify_compiler::compile(&parsed_a);

    let source_b = "structure S { #precision(bits=64) param x : Real }";
    let parsed_b = reify_syntax::parse(source_b, path.clone());
    assert!(
        parsed_b.errors.is_empty(),
        "parse errors in b: {:?}",
        parsed_b.errors
    );
    let compiled_b = reify_compiler::compile(&parsed_b);

    assert_ne!(
        compiled_a.content_hash, compiled_b.content_hash,
        "sources differing only in block-level pragma should produce different content_hashes"
    );

    // Determinism: compiling the same source twice yields the same hash.
    let parsed_a2 = reify_syntax::parse(source_a, path.clone());
    let compiled_a2 = reify_compiler::compile(&parsed_a2);
    assert_eq!(
        compiled_a.content_hash, compiled_a2.content_hash,
        "same source compiled twice should produce identical content_hashes"
    );
}

/// Parameterized test covering the remaining (arg variant × value variant) combinations
/// for module-level pragma hashing that are not covered by
/// `module_pragma_change_changes_module_content_hash` (which exercises KeyValue + Number).
///
/// Combined with that test, these cases give full coverage of all four `PragmaValue`
/// variants (Ident, Number, String, Bool) and both `PragmaArg` variants (Bare, KeyValue)
/// as encoded by `hash_pragma_arg` + `hash_pragma_value` in compile_builder/hash.rs.
///
/// Each case is a characterization/regression test: `hash_pragma_value` already encodes
/// every variant with a distinct kind-tag prefix, so these pass on current main.
/// They guard against a regression that drops or merges kind-tag prefixes and thereby
/// produces silent hash collisions between pragma variants.
///
/// Module-level coverage is sufficient here because both module-level and block-level pragma
/// hashing call the same `hash_pragma` helper (compile_builder/hash.rs). A variant-encoding
/// bug in `hash_pragma_value` would surface identically on either path; the block-level
/// path is independently verified by `block_pragma_change_changes_module_content_hash`.
#[test]
fn pragma_value_variants_produce_distinct_content_hashes() {
    let path = reify_core::ModulePath::single("m");

    let cases: &[(&str, &str, &str)] = &[
        // Bare + Ident: #precision(bare_ident_a) vs #precision(bare_ident_b)
        (
            "Bare+Ident",
            "#precision(bare_ident_a)\nstructure S { param x : Real }",
            "#precision(bare_ident_b)\nstructure S { param x : Real }",
        ),
        // KeyValue + Bool: #flag(enabled=true) vs #flag(enabled=false)
        (
            "KeyValue+Bool",
            "#flag(enabled=true)\nstructure S { param x : Real }",
            "#flag(enabled=false)\nstructure S { param x : Real }",
        ),
        // KeyValue + String: #tag(name="a") vs #tag(name="b")
        (
            "KeyValue+String",
            r#"#tag(name="a")
structure S { param x : Real }"#,
            r#"#tag(name="b")
structure S { param x : Real }"#,
        ),
    ];

    for &(label, source_a, source_b) in cases {
        let parsed_a = reify_syntax::parse(source_a, path.clone());
        assert!(
            parsed_a.errors.is_empty(),
            "[{label}] parse errors in a: {:?}",
            parsed_a.errors
        );
        let compiled_a = reify_compiler::compile(&parsed_a);

        let parsed_b = reify_syntax::parse(source_b, path.clone());
        assert!(
            parsed_b.errors.is_empty(),
            "[{label}] parse errors in b: {:?}",
            parsed_b.errors
        );
        let compiled_b = reify_compiler::compile(&parsed_b);

        assert_ne!(
            compiled_a.content_hash, compiled_b.content_hash,
            "[{label}] sources differing only in pragma value should produce different content_hashes"
        );
    }
}

// ── Step C: characterization tests ───────────────────────────────────────────

/// Characterization: block-level pragma on an occurrence def is propagated to
/// TopologyTemplate.pragmas via EntityDefRef::from(&OccurrenceDef) → compile_entity
/// → pragmas: structure.pragmas.to_vec().
///
/// Mirrors `structure_pragma_propagated_to_topology_template`, but for occurrences.
/// No implementation change needed — this guards existing behavior.
#[test]
fn occurrence_pragma_propagated_to_topology_template() {
    let module = compile_source(r#"occurrence def O { #solver(backend="ipopt") param x : Real }"#);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );

    let template = module
        .templates
        .iter()
        .find(|t| t.name == "O")
        .expect("template named 'O' not found");

    assert_eq!(
        template.entity_kind,
        reify_compiler::EntityKind::Occurrence,
        "expected entity_kind Occurrence"
    );
    assert_eq!(
        template.pragmas.len(),
        1,
        "expected 1 pragma on occurrence template, got {}: {:?}",
        template.pragmas.len(),
        template.pragmas
    );
    let solver = &template.pragmas[0];
    assert_eq!(solver.name, "solver", "expected pragma name 'solver'");
    assert_eq!(solver.args.len(), 1, "expected 1 arg on #solver");
    match &solver.args[0] {
        reify_ast::PragmaArg::KeyValue { key, value } => {
            assert_eq!(key, "backend");
            assert_eq!(value, &reify_ast::PragmaValue::String("ipopt".to_string()));
        }
        other => panic!("expected KeyValue arg on #solver, got: {:?}", other),
    }
}

/// Characterization: `#no_prelude` at module level is stored on CompiledModule.pragmas
/// via `pragmas: parsed.pragmas.clone()` in ctx.rs.
///
/// Complements the behavioral tests (no_prelude_simple_structure_compiles_clean,
/// no_prelude_suppresses_stdlib_units) with a storage assertion. Guards ctx.rs:161.
#[test]
fn no_prelude_is_stored_on_compiled_module_pragmas() {
    let module = compile_source_with_stdlib("#no_prelude\nstructure S { param x : Real = 1.0 }");
    assert!(
        module.pragmas.iter().any(|p| p.name == "no_prelude"),
        "expected #no_prelude in module.pragmas, got: {:?}",
        module.pragmas
    );
}

// ── Task 2296: #precision pragma — default_tolerance plumbing ────────────────

/// Without any `#precision` pragma, `module.default_tolerance` is `None`.
#[test]
fn default_tolerance_none_when_no_precision_pragma() {
    let module = compile_source("structure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None when no #precision pragma, got {:?}",
        module.default_tolerance
    );
}

/// `#precision(0.001m)` at module level sets `default_tolerance = Some(0.001)`.
#[test]
fn precision_pragma_with_metres_quantity_sets_default_tolerance() {
    let module = compile_source("#precision(0.001m)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.default_tolerance,
        Some(0.001),
        "expected default_tolerance Some(0.001) for #precision(0.001m)"
    );
}

/// `#precision(1mm)` converts to 0.001 metres on `default_tolerance`.
#[test]
fn precision_pragma_with_mm_unit_converts_to_metres() {
    let module = compile_source("#precision(1mm)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.default_tolerance,
        Some(0.001),
        "expected default_tolerance Some(0.001) for #precision(1mm)"
    );
}

/// `#precision(2cm)` converts to 0.02 metres on `default_tolerance`.
#[test]
fn precision_pragma_with_cm_unit_converts_to_metres() {
    let module = compile_source("#precision(2cm)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.default_tolerance,
        Some(0.02),
        "expected default_tolerance Some(0.02) for #precision(2cm)"
    );
}

/// Multiple module-level `#precision` pragmas: first wins, the second emits
/// exactly one warning indicating it is ignored.
#[test]
fn multiple_module_level_precision_pragmas_first_wins() {
    let module =
        compile_source("#precision(0.001m)\n#precision(0.002m)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.default_tolerance,
        Some(0.001),
        "expected default_tolerance Some(0.001) (first wins) for the duplicate pragma case"
    );

    // Filter warnings whose message mentions one of the "ignored / first wins /
    // subsequent" keywords. The PRD requires *exactly one* such warning — for the
    // second `#precision`, not the first.
    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            let m = d.message.to_lowercase();
            m.contains("ignored") || m.contains("first wins") || m.contains("subsequent")
        })
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 warning for subsequent #precision, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Malformed first `#precision` does not consume the "first wins" slot:
/// `#precision(0.001s)` (wrong dimension — Time, not Length) emits exactly one
/// warning mentioning "Length", but leaves the slot open so the following
/// `#precision(0.001m)` is still recognised and stored.
///
/// Regression test for the bug where `first_seen = true` fired before the
/// inner arg validation, causing the second well-formed pragma to be treated as
/// a duplicate ("subsequent #precision pragma ignored; first one wins").
#[test]
fn malformed_then_valid_precision_pragmas_recover() {
    let module =
        compile_source("#precision(0.001s)\n#precision(0.001m)\nstructure S { param x : Real }");

    // (a) The well-formed second pragma must be stored.
    assert_eq!(
        module.default_tolerance,
        Some(0.001),
        "expected default_tolerance Some(0.001) from the well-formed second #precision, \
         got {:?}",
        module.default_tolerance
    );

    // (b) Exactly one warning mentioning "Length" — from the malformed first
    // pragma's dimension mismatch.
    let length_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.to_lowercase().contains("length"))
        .collect();
    assert_eq!(
        length_warns.len(),
        1,
        "expected exactly 1 'Length' warning for #precision(0.001s), got {}: {:?}",
        length_warns.len(),
        warnings_only(&module)
    );

    // (c) Zero warnings whose message contains "subsequent" — the valid second
    // pragma must NOT be flagged as a duplicate.
    let subsequent_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("subsequent"))
        .collect();
    assert!(
        subsequent_warns.is_empty(),
        "expected zero 'subsequent' warnings (second well-formed #precision must not be \
         treated as duplicate), got {}: {:?}",
        subsequent_warns.len(),
        subsequent_warns
    );

    // No errors.
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
}

/// `#precision(0.001s)` (a Time quantity, not a Length) emits a warning that
/// mentions "Length" and does not set `default_tolerance`. Crucially the
/// warning must NOT be the generic "unknown pragma" warning (which is reserved
/// for unrecognised pragma NAMES, not unrecognised arg shapes).
#[test]
fn precision_pragma_with_non_length_unit_warns_and_does_not_set_tolerance() {
    let module = compile_source("#precision(0.001s)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for non-Length unit, got {:?}",
        module.default_tolerance
    );

    // Exactly one warning whose message mentions "Length" (case-insensitive)
    // and is NOT the generic "unknown pragma" warning.
    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            let m = d.message.to_lowercase();
            m.contains("length") && !m.contains("unknown pragma")
        })
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 warning mentioning 'Length' for #precision(0.001s), got {}: {:?}",
        warns.len(),
        warns
    );
}

/// `#precision(float64)` is the legacy ident form: emit a single Info-severity
/// diagnostic explaining it is recognised but ignored, and tell the user to
/// use a Length literal instead. Does not set `default_tolerance`.
#[test]
fn precision_pragma_with_legacy_float64_ident_emits_info() {
    let module = compile_source("#precision(float64)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for #precision(float64), got {:?}",
        module.default_tolerance
    );

    let infos: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Info
                && d.message.contains("recognised but ignored")
                && d.message.contains("Length literal")
        })
        .collect();
    assert_eq!(
        infos.len(),
        1,
        "expected exactly 1 info diagnostic for #precision(float64), got {}: {:?}",
        infos.len(),
        infos
    );
}

/// `#precision(0.001)` — bare number (no unit) — emits exactly one warning that
/// mentions "Length literal" and the example "0.001m"; default_tolerance stays
/// None.
#[test]
fn precision_pragma_with_bare_number_warns_to_use_length_literal() {
    let module = compile_source("#precision(0.001)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for bare-number #precision, got {:?}",
        module.default_tolerance
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("Length literal") && d.message.contains("0.001m"))
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 warning mentioning 'Length literal' and '0.001m' for #precision(0.001), got {}: {:?}",
        warns.len(),
        warns
    );
}

/// `#precision(value=64)` — key=value form — emits exactly one warning that
/// mentions "expected a Length literal"; default_tolerance stays None. Coexists
/// with the existing `module_pragmas_stored_on_compiled_module` test which only
/// checks `errors_only` (so adding a warning is safe).
#[test]
fn precision_pragma_with_keyvalue_arg_warns_unrecognised_form() {
    let module = compile_source("#precision(value=64)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for key=value #precision, got {:?}",
        module.default_tolerance
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("expected a Length literal"))
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 warning mentioning 'expected a Length literal' for #precision(value=64), got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Helper: filter warnings that match the block-level "deferred to v0.2"
/// shape — message contains "ignored in v0.1" AND ("v0.2" OR "per-block").
fn deferred_v02_warnings(module: &reify_compiler::CompiledModule) -> Vec<&reify_core::Diagnostic> {
    warnings_only(module)
        .into_iter()
        .filter(|d| {
            d.message.contains("ignored in v0.1")
                && (d.message.contains("v0.2") || d.message.contains("per-block"))
        })
        .collect()
}

/// Block-level `#precision` on a structure emits exactly one "ignored in v0.1;
/// per-block tolerance deferred to v0.2" warning, leaves default_tolerance
/// unset, and produces no errors.
#[test]
fn block_level_precision_pragma_emits_deferred_warning() {
    let module = compile_source("structure S { #precision(0.001m) param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "block-level #precision must NOT set the module default, got {:?}",
        module.default_tolerance
    );

    let warns = deferred_v02_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for block-level #precision, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Same deferred-warning behaviour for trait-level `#precision`.
#[test]
fn trait_level_precision_pragma_emits_deferred_warning() {
    let module = compile_source("trait T { #precision(0.001m) param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "trait-level #precision must NOT set the module default, got {:?}",
        module.default_tolerance
    );

    let warns = deferred_v02_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for trait-level #precision, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Same deferred-warning behaviour for purpose-level `#precision`.
#[test]
fn purpose_level_precision_pragma_emits_deferred_warning() {
    let source = r#"
        structure S { param x : Real = 0.0 }
        purpose p(s : Structure) {
            #precision(0.001m)
            constraint 1 > 0
        }
    "#;
    let module = compile_source(source);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "purpose-level #precision must NOT set the module default, got {:?}",
        module.default_tolerance
    );

    let warns = deferred_v02_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for purpose-level #precision, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Same deferred-warning behaviour for `constraint def`-level `#precision`.
///
/// `warn_block_level_precision` walks `module.constraint_defs` alongside
/// templates / trait_defs / compiled_purposes. Without this test, a refactor
/// that dropped the constraint-def branch would slip through unnoticed.
#[test]
fn constraint_def_level_precision_pragma_emits_deferred_warning() {
    let source = r#"
        constraint def C { #precision(0.001m) param x : Real }
    "#;
    let module = compile_source(source);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "constraint-def-level #precision must NOT set the module default, got {:?}",
        module.default_tolerance
    );

    let warns = deferred_v02_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for constraint-def-level \
         #precision, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// `#precision()` (zero args) hits the catch-all "expected a Length literal"
/// branch and emits exactly one warning; `default_tolerance` stays None.
///
/// Distinct match arm from the bare-Number / KeyValue / float64-Ident cases.
#[test]
fn precision_pragma_with_zero_args_warns_and_does_not_set_tolerance() {
    let module = compile_source("#precision()\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for zero-arg #precision, got {:?}",
        module.default_tolerance
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("expected a Length literal"))
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 'expected a Length literal' warning for #precision(), got {}: {:?}",
        warns.len(),
        warns
    );
}

/// `#precision(0.001m, 0.002m)` (multi-arg) hits the catch-all branch and emits
/// exactly one warning; `default_tolerance` stays None even though the first
/// arg in isolation would have been a valid Length quantity. Multi-arg is its
/// own match arm — the catch-all `_` — separate from the well-formed
/// single-Quantity arm above it.
#[test]
fn precision_pragma_with_multiple_args_warns_and_does_not_set_tolerance() {
    let module = compile_source("#precision(0.001m, 0.002m)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for multi-arg #precision, got {:?}",
        module.default_tolerance
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("expected a Length literal"))
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 'expected a Length literal' warning for multi-arg \
         #precision, got {}: {:?}",
        warns.len(),
        warns
    );
}

// ── Amendment round 2: extra unit + bare-value coverage ──────────────────────

/// `#precision(1in)` converts the inch literal to its SI metres value.
///
/// The `in` arm in `unit_to_scalar` is the only imperial Length unit we
/// promise to support in v0.1. Without this test, a regression that dropped
/// the `in` match arm would leave the only failing assertion in much further
/// downstream tests.
#[test]
fn precision_pragma_with_in_unit_converts_to_metres() {
    let module = compile_source("#precision(1in)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.default_tolerance,
        Some(0.0254),
        "expected default_tolerance Some(0.0254) for #precision(1in)"
    );
}

/// `#precision("0.001m")` — a bare String argument — hits the catch-all `_`
/// match arm and emits exactly one "expected a Length literal" warning;
/// default_tolerance stays None.
#[test]
fn precision_pragma_with_bare_string_warns_and_does_not_set_tolerance() {
    let module = compile_source("#precision(\"0.001m\")\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for bare-string #precision, got {:?}",
        module.default_tolerance
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("expected a Length literal"))
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 'expected a Length literal' warning for #precision(\"0.001m\"), \
         got {}: {:?}",
        warns.len(),
        warns
    );
}

/// `#precision(true)` — a bare Bool argument — hits the catch-all `_` match
/// arm and emits exactly one "expected a Length literal" warning;
/// default_tolerance stays None.
#[test]
fn precision_pragma_with_bare_bool_warns_and_does_not_set_tolerance() {
    let module = compile_source("#precision(true)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for bare-bool #precision, got {:?}",
        module.default_tolerance
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("expected a Length literal"))
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 'expected a Length literal' warning for #precision(true), \
         got {}: {:?}",
        warns.len(),
        warns
    );
}

/// `#precision(somename)` — a bare Ident other than the legacy `float64` —
/// hits the catch-all `_` match arm and emits exactly one "expected a Length
/// literal" warning; default_tolerance stays None.
///
/// Distinguishes the catch-all branch from the float64-Ident special case
/// (which emits an Info diagnostic with different text).
#[test]
fn precision_pragma_with_non_float64_ident_warns_and_does_not_set_tolerance() {
    let module = compile_source("#precision(somename)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for non-float64-ident #precision, got {:?}",
        module.default_tolerance
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("expected a Length literal"))
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 'expected a Length literal' warning for #precision(somename), \
         got {}: {:?}",
        warns.len(),
        warns
    );
}

// ── Amendment round 2: tolerance range bounds ────────────────────────────────

/// `#precision(0m)` — explicit zero tolerance — is rejected with a "must be
/// positive" warning; default_tolerance stays None so the engine falls back to
/// its built-in default.
#[test]
fn precision_pragma_with_zero_tolerance_warns_and_does_not_set_tolerance() {
    let module = compile_source("#precision(0m)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for #precision(0m), got {:?}",
        module.default_tolerance
    );

    let warns = pragma_warnings(&module, "must be positive");
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 'must be positive' warning for #precision(0m), got {}: {:?}",
        warns.len(),
        warns
    );
}

/// `#precision(1000m)` — far above the v0.1 cap of 1.0m — is rejected with a
/// "exceeds the v0.1 cap" warning; default_tolerance stays None so the engine
/// falls back to its built-in default.
#[test]
fn precision_pragma_above_cap_warns_and_does_not_set_tolerance() {
    let module = compile_source("#precision(1000m)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.default_tolerance.is_none(),
        "expected default_tolerance None for #precision(1000m), got {:?}",
        module.default_tolerance
    );

    let warns = pragma_warnings(&module, "exceeds the v0.1 cap");
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 'exceeds the v0.1 cap' warning for #precision(1000m), got {}: {:?}",
        warns.len(),
        warns
    );
}

/// `#precision` with a negative, NaN, or infinite SI value emits an **error**
/// (not a warning) and leaves `default_tolerance` as `None`.
///
/// The grammar's `\d+(\.\d+)?` regex only produces non-negative finite f64
/// values from source, so these branches cannot be reached via
/// `compile_source`. The test constructs a `ParsedModule` directly (injection)
/// with `value: -0.001` / `value: f64::NAN` / `value: f64::INFINITY` /
/// `value: f64::NEG_INFINITY` to exercise the full not-finite domain.
///
/// Regression guard: the existing `precision_pragma_with_zero_tolerance_warns_and_does_not_set_tolerance`
/// and `precision_pragma_above_cap_warns_and_does_not_set_tolerance` tests (for
/// `0m` and `1000m`) must still produce **warnings** after Fix 2 — their
/// severity must NOT have been upgraded to error (the split is < 0 → error,
/// == 0 → warning, > cap → warning).
#[test]
fn precision_pragma_with_negative_or_nan_quantity_emits_error_via_injection() {
    // Helper: build a ParsedModule with a single #precision pragma whose
    // PragmaValue::Quantity has a custom value (bypassing the parser).
    fn injected_precision_module(value: f64) -> reify_compiler::CompiledModule {
        let pragma = reify_ast::Pragma {
            name: "precision".to_string(),
            args: vec![reify_ast::PragmaArg::Bare(
                reify_ast::PragmaValue::Quantity {
                    value,
                    unit: "m".to_string(),
                },
            )],
            span: reify_core::SourceSpan::new(0, 10),
        };
        let parsed = reify_ast::ParsedModule {
            path: reify_core::ModulePath::single("test-injection"),
            declarations: vec![],
            errors: vec![],
            content_hash: reify_core::ContentHash(0),
            pragmas: vec![pragma],
            declared_module_path: None,
        };
        reify_compiler::compile(&parsed)
    }

    // ── table-driven: negative / NaN / INFINITY / NEG_INFINITY ──────────────
    let cases: &[(f64, &str, &str)] = &[
        (-0.001, "must be positive", "negative"),
        (f64::NAN, "not finite", "NaN"),
        (f64::INFINITY, "not finite", "INFINITY"),
        (f64::NEG_INFINITY, "not finite", "NEG_INFINITY"),
    ];
    for (value, expected_substr, label) in cases {
        let module = injected_precision_module(*value);
        assert!(
            module.default_tolerance.is_none(),
            "[{label}] expected default_tolerance None for #precision({value} m), got {:?}",
            module.default_tolerance,
        );
        let matched: Vec<_> = module
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Severity::Error
                    && d.message.contains("#precision")
                    && d.message.contains(expected_substr)
            })
            .collect();
        assert_eq!(
            matched.len(),
            1,
            "[{label}] expected exactly 1 error mentioning '#precision' + '{expected_substr}' \
             for #precision({value} m), got {}: {:?}",
            matched.len(),
            module.diagnostics,
        );
    }

    // ── regression guard: zero and above-cap still produce WARNINGS ───────────
    {
        let zero_module = compile_source("#precision(0m)\nstructure S { param x : Real }");
        assert!(
            errors_only(&zero_module).is_empty(),
            "regression: #precision(0m) must still produce a warning (not an error), \
             got errors: {:?}",
            errors_only(&zero_module)
        );
        let zero_warns = pragma_warnings(&zero_module, "must be positive");
        assert_eq!(
            zero_warns.len(),
            1,
            "regression: expected exactly 1 'must be positive' warning for #precision(0m), \
             got {}: {:?}",
            zero_warns.len(),
            zero_warns
        );
    }
    {
        let cap_module = compile_source("#precision(1000m)\nstructure S { param x : Real }");
        assert!(
            errors_only(&cap_module).is_empty(),
            "regression: #precision(1000m) must still produce a warning (not an error), \
             got errors: {:?}",
            errors_only(&cap_module)
        );
        let cap_warns = pragma_warnings(&cap_module, "exceeds the v0.1 cap");
        assert_eq!(
            cap_warns.len(),
            1,
            "regression: expected exactly 1 'exceeds the v0.1 cap' warning for #precision(1000m), \
             got {}: {:?}",
            cap_warns.len(),
            cap_warns
        );
    }
}

/// `#precision(1m)` — exactly at the v0.1 cap — is accepted (the bound is
/// inclusive on the upper end).
#[test]
fn precision_pragma_at_upper_cap_is_accepted() {
    let module = compile_source("#precision(1m)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.default_tolerance,
        Some(1.0),
        "expected default_tolerance Some(1.0) for #precision(1m) (cap is inclusive)"
    );
}

// ── Task 2305: #version pragma — declared_version plumbing ────────────────────

/// Without any `#version` pragma, `module.declared_version` is `None`.
#[test]
fn version_pragma_absent_keeps_declared_version_none() {
    let module = compile_source("structure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.declared_version.is_none(),
        "expected declared_version None when no #version pragma, got {:?}",
        module.declared_version
    );
}

/// `#version(0.1)` (Number form, supported version) sets
/// `declared_version = Some((0, 1))` and emits no errors or warnings about version.
#[test]
fn version_pragma_with_number_form_zero_one_sets_declared_version() {
    let module = compile_source("#version(0.1)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.declared_version,
        Some((0, 1)),
        "expected declared_version Some((0, 1)) for #version(0.1)"
    );
    let version_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("version"))
        .collect();
    assert_eq!(
        version_warns.len(),
        0,
        "expected zero 'version'-mentioning warnings for in-range #version(0.1), got {}: {:?}",
        version_warns.len(),
        version_warns
    );
}

/// `#version("0.1")` (String form, supported version) sets
/// `declared_version = Some((0, 1))` and emits no errors or warnings about version.
#[test]
fn version_pragma_with_string_form_zero_one_sets_declared_version() {
    let module = compile_source("#version(\"0.1\")\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.declared_version,
        Some((0, 1)),
        "expected declared_version Some((0, 1)) for #version(\"0.1\")"
    );
    let version_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("version"))
        .collect();
    assert_eq!(
        version_warns.len(),
        0,
        "expected zero 'version'-mentioning warnings for in-range #version(\"0.1\"), got {}: {:?}",
        version_warns.len(),
        version_warns
    );
}

/// `#version(0.2)` declares a too-new version: emits exactly one error
/// mentioning both "module declares version 0.2" and "this compiler supports
/// up to 0.1", and stores `Some((0, 2))` (storage = declared, per design).
#[test]
fn version_pragma_too_new_number_form_emits_error_with_supported_wording() {
    let module = compile_source("#version(0.2)\nstructure S { param x : Real }");
    let errors: Vec<_> = errors_only(&module);
    let version_errors: Vec<_> = errors
        .iter()
        .filter(|d| {
            d.message.contains("module declares version 0.2")
                && d.message.contains("this compiler supports up to 0.1")
        })
        .collect();
    assert_eq!(
        version_errors.len(),
        1,
        "expected exactly 1 too-new version error for #version(0.2), got {}: {:?}",
        version_errors.len(),
        errors
    );
    assert_eq!(
        module.declared_version,
        Some((0, 2)),
        "expected declared_version Some((0, 2)) for #version(0.2) (storage reflects declared)"
    );
}

/// `#version("1.0")` (String form, too new): same error wording, declared_version
/// reflects the user-declared (1, 0).
#[test]
fn version_pragma_too_new_string_form_emits_error_with_supported_wording() {
    let module = compile_source("#version(\"1.0\")\nstructure S { param x : Real }");
    let errors: Vec<_> = errors_only(&module);
    let version_errors: Vec<_> = errors
        .iter()
        .filter(|d| {
            d.message.contains("module declares version 1.0")
                && d.message.contains("this compiler supports up to 0.1")
        })
        .collect();
    assert_eq!(
        version_errors.len(),
        1,
        "expected exactly 1 too-new version error for #version(\"1.0\"), got {}: {:?}",
        version_errors.len(),
        errors
    );
    assert_eq!(
        module.declared_version,
        Some((1, 0)),
        "expected declared_version Some((1, 0)) for #version(\"1.0\") (storage reflects declared)"
    );
}

/// `#version(0.0)` declares a too-old version: zero errors, exactly one warning
/// containing "declared version 0.0", "predates the first stable language",
/// and "treating as 0.1". `declared_version` reflects the user-declared tuple.
#[test]
fn version_pragma_too_old_emits_warning_predates_stable() {
    let module = compile_source("#version(0.0)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors for #version(0.0): {:?}",
        errors_only(&module)
    );
    let predates_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            d.message.contains("declared version 0.0")
                && d.message.contains("predates the first stable language")
                && d.message.contains("treating as 0.1")
        })
        .collect();
    assert_eq!(
        predates_warns.len(),
        1,
        "expected exactly 1 too-old version warning for #version(0.0), got {}: {:?}",
        predates_warns.len(),
        warnings_only(&module)
    );
    assert_eq!(
        module.declared_version,
        Some((0, 0)),
        "expected declared_version Some((0, 0)) for #version(0.0) (storage reflects declared)"
    );
}

/// Multiple module-level `#version` pragmas: per PRD §5, this is an error
/// (escalated from the #precision "first wins" warning). The first pragma's
/// declared value is still stored on `module.declared_version`; the second
/// emits exactly one error containing "at most one #version declaration per
/// module". No warnings about version. Naming mirrors the analogous
/// `multiple_module_level_precision_pragmas_first_wins` test above.
#[test]
fn multiple_version_pragmas_emit_error_at_most_one() {
    let module = compile_source("#version(0.1)\n#version(0.1)\nstructure S { param x : Real }");

    let at_most_errs: Vec<_> = errors_only(&module)
        .into_iter()
        .filter(|d| {
            d.message
                .contains("at most one #version declaration per module")
        })
        .collect();
    assert_eq!(
        at_most_errs.len(),
        1,
        "expected exactly 1 'at most one #version' error, got {}: {:?}",
        at_most_errs.len(),
        errors_only(&module)
    );

    assert_eq!(
        module.declared_version,
        Some((0, 1)),
        "expected declared_version Some((0, 1)) (first wins) for duplicate #version"
    );

    // No warnings about version (the duplicate is an error, not a warning).
    let version_warns = pragma_warnings(&module, "version");
    assert!(
        version_warns.is_empty(),
        "expected zero version warnings for duplicate #version, got: {:?}",
        version_warns
    );
}

/// Malformed first `#version` does not consume the "first wins" slot:
/// `#version("foo")` (unparseable string) emits exactly one "MAJOR.MINOR"
/// warning, but leaves the slot open so the following `#version(1.2)`
/// (too-new but well-formed) is still recognised and stored.
///
/// Regression test for the bug where `first_seen = true` fired before the
/// arg parse, causing the second well-formed pragma to be treated as a
/// duplicate ("at most one #version declaration per module" error).
#[test]
fn malformed_then_valid_version_pragmas_recover() {
    let module = compile_source("#version(\"foo\")\n#version(1.2)\nstructure S { param x : Real }");

    // (a) The well-formed second pragma's tuple must be stored.
    assert_eq!(
        module.declared_version,
        Some((1, 2)),
        "expected declared_version Some((1, 2)) from the well-formed second #version, \
         got {:?}",
        module.declared_version
    );

    // (b) Exactly one warning mentioning "version" + "MAJOR.MINOR" — from the
    // malformed first pragma's bad string "foo".
    let form_hint_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("version") && d.message.contains("MAJOR.MINOR"))
        .collect();
    assert_eq!(
        form_hint_warns.len(),
        1,
        "expected exactly 1 warning mentioning 'version' + 'MAJOR.MINOR' for #version(\"foo\"), \
         got {}: {:?}",
        form_hint_warns.len(),
        warnings_only(&module)
    );

    // (c) Exactly one error containing "module declares version 1.2" and
    // "this compiler supports up to 0.1" — the too-new error for the valid
    // second pragma being recognised.
    let too_new_errors: Vec<_> = errors_only(&module)
        .into_iter()
        .filter(|d| {
            d.message.contains("module declares version 1.2")
                && d.message.contains("this compiler supports up to 0.1")
        })
        .collect();
    assert_eq!(
        too_new_errors.len(),
        1,
        "expected exactly 1 too-new error for #version(1.2), got {}: {:?}",
        too_new_errors.len(),
        errors_only(&module)
    );

    // (d) Zero errors containing "at most one #version declaration per module" —
    // the valid second pragma must NOT be flagged as a duplicate.
    let at_most_errs: Vec<_> = errors_only(&module)
        .into_iter()
        .filter(|d| {
            d.message
                .contains("at most one #version declaration per module")
        })
        .collect();
    assert!(
        at_most_errs.is_empty(),
        "expected zero 'at most one' errors (second well-formed #version must not be \
         treated as duplicate), got {}: {:?}",
        at_most_errs.len(),
        at_most_errs
    );
}

/// Malformed `#version` arg shapes emit exactly one warning mentioning
/// "version" + "expected" + the form hint "MAJOR.MINOR", produce zero
/// errors, and leave `module.declared_version` as None. Covers representative
/// shapes: bare String with bad component count or non-numeric components,
/// no args, Bool, KeyValue, and Quantity. Mirrors the catch-all coverage
/// of `precision_pragma_with_*_warns_and_does_not_set_tolerance` tests.
#[test]
fn version_pragma_malformed_args_emit_warning_and_leave_declared_version_none() {
    let cases: &[(&str, &str)] = &[
        // (source, label-for-failure-message)
        (
            "#version(\"foo\")\nstructure S { param x : Real }",
            "string-no-dot",
        ),
        (
            "#version(\"0.1.2\")\nstructure S { param x : Real }",
            "three-component-string",
        ),
        (
            "#version(\"a.b\")\nstructure S { param x : Real }",
            "non-numeric-components",
        ),
        ("#version\nstructure S { param x : Real }", "no-args"),
        ("#version(true)\nstructure S { param x : Real }", "bool-arg"),
        (
            "#version(value=0.1)\nstructure S { param x : Real }",
            "key-value-arg",
        ),
        (
            "#version(0.001m)\nstructure S { param x : Real }",
            "quantity-arg",
        ),
    ];

    for (source, label) in cases {
        let module = compile_source(source);

        assert!(
            errors_only(&module).is_empty(),
            "[{label}] unexpected errors for malformed #version: {:?}",
            errors_only(&module)
        );
        assert!(
            module.declared_version.is_none(),
            "[{label}] expected declared_version None for malformed #version, got {:?}",
            module.declared_version
        );

        // Warnings mentioning "version" with the substantive contract: an
        // "expected" form hint that names the MAJOR.MINOR shape the user
        // should write. We pin both substrings (rather than `expected ||
        // malformed`) so a future wording shift is caught here.
        let version_warns: Vec<_> = warnings_only(&module)
            .into_iter()
            .filter(|d| {
                d.message.contains("version")
                    && d.message.contains("expected")
                    && d.message.contains("MAJOR.MINOR")
            })
            .collect();
        assert_eq!(
            version_warns.len(),
            1,
            "[{label}] expected exactly 1 malformed-version warning mentioning \
             'expected' + 'MAJOR.MINOR', got {}: {:?}",
            version_warns.len(),
            warnings_only(&module)
        );
    }
}

// ── Task 2300: #solver pragma — solver_pragma plumbing ───────────────────────

/// Without any `#solver` pragma, `module.solver_pragma` is `None`.
#[test]
fn solver_pragma_absent_keeps_solver_pragma_none() {
    let module = compile_source("structure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.solver_pragma.is_none(),
        "expected solver_pragma None when no #solver pragma, got {:?}",
        module.solver_pragma
    );
}

/// `#solver(libslvs)` (single bare ident arg) sets
/// `solver_pragma = Some(SolverPragma { name: "libslvs", options: empty })`,
/// emits no errors, and emits no warnings about expected/ignored/unknown forms.
#[test]
fn solver_pragma_with_bare_ident_sets_name_and_empty_options() {
    let module = compile_source("#solver(libslvs)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    let solver_pragma = module
        .solver_pragma
        .as_ref()
        .expect("expected solver_pragma Some(_) for #solver(libslvs)");
    assert_eq!(
        solver_pragma.name, "libslvs",
        "expected solver_pragma.name == \"libslvs\""
    );
    assert!(
        solver_pragma.options.is_empty(),
        "expected solver_pragma.options to be empty, got: {:?}",
        solver_pragma.options
    );

    // No malformed-shape, deferred-to-v0.2, or unknown-back-end warnings about #solver.
    let bad_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            let m = d.message.to_lowercase();
            m.contains("#solver")
                && (m.contains("expected") || m.contains("ignored") || m.contains("unknown"))
        })
        .collect();
    assert!(
        bad_warns.is_empty(),
        "expected no #solver expected/ignored/unknown warnings for #solver(libslvs), got: {:?}",
        bad_warns
    );
}

/// `#solver(argmin, threads=4, mode="fast", strict=true)` populates the typed
/// options map with three entries. Iteration order is alphabetical (BTreeMap):
/// mode → "fast", strict → true, threads → 4.
#[test]
fn solver_pragma_with_keyvalue_args_populates_options() {
    let module = compile_source(
        r#"#solver(argmin, threads=4, mode="fast", strict=true)
structure S { param x : Real }"#,
    );
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    let solver_pragma = module
        .solver_pragma
        .as_ref()
        .expect("expected solver_pragma Some(_) for #solver(argmin, ...)");
    assert_eq!(solver_pragma.name, "argmin");

    // BTreeMap iteration is alphabetical: mode, strict, threads.
    let pairs: Vec<(&String, &reify_ast::PragmaValue)> = solver_pragma.options.iter().collect();
    assert_eq!(
        pairs.len(),
        3,
        "expected 3 option entries, got {}: {:?}",
        pairs.len(),
        solver_pragma.options
    );
    assert_eq!(pairs[0].0, "mode");
    assert_eq!(
        pairs[0].1,
        &reify_ast::PragmaValue::String("fast".to_string())
    );
    assert_eq!(pairs[1].0, "strict");
    assert_eq!(pairs[1].1, &reify_ast::PragmaValue::Bool(true));
    assert_eq!(pairs[2].0, "threads");
    assert_eq!(pairs[2].1, &reify_ast::PragmaValue::Number(4.0));
}

/// Malformed `#solver` arg shapes leave `solver_pragma` as `None`, produce
/// zero errors, and emit exactly one warning whose message contains both
/// "#solver" and "expected" + "ident" (the form hint mentions a back-end
/// name identifier). Mirrors the analogous version-pragma malformed-args
/// coverage above.
#[test]
fn solver_pragma_malformed_args_emit_warning_and_leave_solver_pragma_none() {
    let cases: &[(&str, &str)] = &[
        // (source, label-for-failure-message)
        ("#solver\nstructure S { param x : Real }", "no-args"),
        ("#solver(42)\nstructure S { param x : Real }", "bare-number"),
        ("#solver(true)\nstructure S { param x : Real }", "bare-bool"),
        (
            "#solver(\"libslvs\")\nstructure S { param x : Real }",
            "bare-string",
        ),
        (
            "#solver(0.001m)\nstructure S { param x : Real }",
            "bare-quantity",
        ),
        (
            "#solver(method=\"gradient\")\nstructure S { param x : Real }",
            "key-value-first",
        ),
        // Multi-element shape whose first element is a non-ident bare value
        // (bare Number + KeyValue). Length > 1, leading element is not an
        // Ident, so the `[Bare(Ident(_)), ..]` arm doesn't match and the
        // single-element `[Bare(_)]` arm doesn't match either — reaches the
        // catch-all `_ =>` arm. Locks in the catch-all's live-handler role.
        (
            "#solver(42, threads=4)\nstructure S { param x : Real }",
            "multi-bare-with-keyvalue",
        ),
    ];

    for (source, label) in cases {
        let module = compile_source(source);

        assert!(
            errors_only(&module).is_empty(),
            "[{label}] unexpected errors for malformed #solver: {:?}",
            errors_only(&module)
        );
        assert!(
            module.solver_pragma.is_none(),
            "[{label}] expected solver_pragma None for malformed #solver, got {:?}",
            module.solver_pragma
        );

        // Exactly one warning whose message contains "#solver" + "expected" +
        // "ident" (the form hint refers to the back-end identifier).
        let warns: Vec<_> = warnings_only(&module)
            .into_iter()
            .filter(|d| {
                d.message.contains("#solver")
                    && d.message.contains("expected")
                    && d.message.contains("ident")
            })
            .collect();
        assert_eq!(
            warns.len(),
            1,
            "[{label}] expected exactly 1 malformed-#solver warning mentioning \
             '#solver' + 'expected' + 'ident', got {}: {:?}",
            warns.len(),
            warnings_only(&module)
        );
    }
}

/// Multiple module-level `#solver` pragmas: first wins, the second emits
/// exactly one warning indicating it is ignored. Mirrors
/// `multiple_module_level_precision_pragmas_first_wins`.
#[test]
fn multiple_module_level_solver_pragmas_first_wins() {
    let module =
        compile_source("#solver(libslvs)\n#solver(argmin)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    let solver_pragma = module
        .solver_pragma
        .as_ref()
        .expect("expected solver_pragma Some(_) for first-wins");
    assert_eq!(
        solver_pragma.name, "libslvs",
        "expected solver_pragma.name == \"libslvs\" (first wins)"
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            let m = d.message.to_lowercase();
            m.contains("ignored") || m.contains("first wins") || m.contains("subsequent")
        })
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 warning for subsequent #solver, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Malformed first `#solver` does not consume the "first wins" slot:
/// `#solver(42)` (bare Number, not a back-end Ident) emits exactly one
/// form-hint warning, but leaves the slot open so the following
/// `#solver(libslvs)` is still recognised and stored.
///
/// Regression test for the bug where `first_seen = true` fired before the
/// args match, causing the second well-formed pragma to be treated as a
/// duplicate ("subsequent #solver pragma ignored; first one wins").
#[test]
fn malformed_then_valid_solver_pragmas_recover() {
    let module = compile_source("#solver(42)\n#solver(libslvs)\nstructure S { param x : Real }");

    // (a) The well-formed second pragma must be stored.
    let solver_pragma = module
        .solver_pragma
        .as_ref()
        .expect("expected solver_pragma Some(_) from the well-formed second #solver(libslvs)");
    assert_eq!(
        solver_pragma.name, "libslvs",
        "expected solver_pragma.name == \"libslvs\" from the well-formed second pragma, \
         got {:?}",
        solver_pragma.name
    );

    // (b) Exactly one warning mentioning "#solver" + "expected" + "ident" —
    // from the malformed first pragma's bare-Number form.
    let form_hint_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            d.message.contains("#solver")
                && d.message.contains("expected")
                && d.message.contains("ident")
        })
        .collect();
    assert_eq!(
        form_hint_warns.len(),
        1,
        "expected exactly 1 '#solver' + 'expected' + 'ident' warning for #solver(42), \
         got {}: {:?}",
        form_hint_warns.len(),
        warnings_only(&module)
    );

    // (c) Zero warnings containing "subsequent" — the valid second pragma must
    // NOT be flagged as a duplicate.
    let subsequent_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("subsequent"))
        .collect();
    assert!(
        subsequent_warns.is_empty(),
        "expected zero 'subsequent' warnings (second well-formed #solver must not be \
         treated as duplicate), got {}: {:?}",
        subsequent_warns.len(),
        subsequent_warns
    );

    // No errors.
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
}

/// Helper: filter warnings that match the block-level `#solver` "deferred to
/// v0.2" shape — message contains "ignored in v0.1" AND ("v0.2" OR
/// "per-block").
fn deferred_v02_solver_warnings(
    module: &reify_compiler::CompiledModule,
) -> Vec<&reify_core::Diagnostic> {
    warnings_only(module)
        .into_iter()
        .filter(|d| {
            d.message.contains("#solver")
                && d.message.contains("ignored in v0.1")
                && (d.message.contains("v0.2") || d.message.contains("per-block"))
        })
        .collect()
}

/// Block-level `#solver` on a structure emits exactly one "ignored in v0.1;
/// per-block solver tuning deferred to v0.2" warning, leaves `solver_pragma`
/// unset, and produces no errors.
#[test]
fn block_level_solver_pragma_on_structure_emits_deferred_warning() {
    let module = compile_source(r#"structure S { #solver(libslvs) param x : Real }"#);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.solver_pragma.is_none(),
        "block-level #solver must NOT set the module field, got {:?}",
        module.solver_pragma
    );

    let warns = deferred_v02_solver_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for structure-level #solver, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Same deferred-warning behaviour for trait-level `#solver`.
#[test]
fn block_level_solver_pragma_on_trait_emits_deferred_warning() {
    let module = compile_source(r#"trait T { #solver(libslvs) param x : Real }"#);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.solver_pragma.is_none(),
        "trait-level #solver must NOT set the module field, got {:?}",
        module.solver_pragma
    );

    let warns = deferred_v02_solver_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for trait-level #solver, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Same deferred-warning behaviour for purpose-level `#solver`.
#[test]
fn block_level_solver_pragma_on_purpose_emits_deferred_warning() {
    let source = r#"
        structure S { param x : Real = 0.0 }
        purpose p(s : Structure) {
            #solver(libslvs)
            constraint 1 > 0
        }
    "#;
    let module = compile_source(source);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.solver_pragma.is_none(),
        "purpose-level #solver must NOT set the module field, got {:?}",
        module.solver_pragma
    );

    let warns = deferred_v02_solver_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for purpose-level #solver, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// `#solver(turbocharger)` (a back-end name not in the v0.1 known list)
/// emits exactly one warning mentioning the user-supplied name + "v0.1"
/// (or "libslvs"/"argmin"/"supports"). Storage on `solver_pragma` mirrors
/// `#version`'s storage-reflects-declared policy: the user-declared name is
/// kept verbatim so downstream tooling and the runtime registry can resolve
/// it. The warning must NOT be the generic "unknown pragma" warning (that's
/// reserved for unknown pragma NAMES, e.g. `#turbo`, not unknown args).
#[test]
fn solver_pragma_unknown_backend_warns_but_stores_name() {
    let module = compile_source("#solver(turbocharger)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    let solver_pragma = module
        .solver_pragma
        .as_ref()
        .expect("expected solver_pragma Some(_) for #solver(turbocharger) (storage = declared)");
    assert_eq!(solver_pragma.name, "turbocharger");
    assert!(solver_pragma.options.is_empty());

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            d.message.contains("turbocharger")
                && (d.message.contains("v0.1")
                    || d.message.contains("libslvs")
                    || d.message.contains("argmin")
                    || d.message.contains("supports"))
        })
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 unknown-back-end warning for #solver(turbocharger), got {}: {:?}",
        warns.len(),
        warnings_only(&module)
    );

    // Pin: this is NOT the generic "unknown pragma" warning.
    assert!(
        pragma_warnings(&module, "unknown pragma").is_empty(),
        "expected no 'unknown pragma' warning for #solver(turbocharger), got: {:?}",
        pragma_warnings(&module, "unknown pragma")
    );
}

/// Same deferred-warning behaviour for `constraint def`-level `#solver`.
#[test]
fn block_level_solver_pragma_on_constraint_def_emits_deferred_warning() {
    let source = r#"
        constraint def C { #solver(libslvs) param x : Real }
    "#;
    let module = compile_source(source);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.solver_pragma.is_none(),
        "constraint-def-level #solver must NOT set the module field, got {:?}",
        module.solver_pragma
    );

    let warns = deferred_v02_solver_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for constraint-def-level #solver, got {}: {:?}",
        warns.len(),
        warns
    );
}

// ── Task 2313: #kernel pragma — kernel_pragma plumbing ─────────────────────────

/// No `#kernel` pragma at all leaves `kernel_pragma` as `None`. Regression
/// pin for the field default after prereq-1.
#[test]
fn kernel_pragma_absent_keeps_kernel_pragma_none() {
    let module = compile_source("structure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.kernel_pragma.is_none(),
        "expected kernel_pragma None when no #kernel pragma, got {:?}",
        module.kernel_pragma
    );
}

/// `#kernel(occt)` (the only valid v0.1 kernel ident) sets
/// `kernel_pragma = Some("occt")`, emits no errors, and emits no warnings about
/// expected/ignored/unknown/deferred forms. Mirrors the structure of
/// `solver_pragma_with_bare_ident_sets_name_and_empty_options`.
#[test]
fn kernel_pragma_with_occt_sets_kernel_pragma() {
    let module = compile_source("#kernel(occt)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.kernel_pragma,
        Some("occt".to_string()),
        "expected kernel_pragma Some(\"occt\") for #kernel(occt), got {:?}",
        module.kernel_pragma
    );

    // No malformed-shape or unknown-kernel warnings about #kernel.
    // (`deferred` was a v0.1-era wording for the not-yet-recognised kernel
    // case; production code no longer emits it on the happy path so it is
    // dropped from the substring filter.)
    let bad_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            let m = d.message.to_lowercase();
            m.contains("#kernel")
                && (m.contains("expected") || m.contains("ignored") || m.contains("unknown"))
        })
        .collect();
    assert!(
        bad_warns.is_empty(),
        "expected no #kernel expected/ignored/unknown warnings for #kernel(occt), got: {:?}",
        bad_warns
    );
}

/// `#kernel(<ident>)` for each of the v0.2 known kernel idents per PRD §10.8
/// (`manifold`, `fidget`, `openvdb`) sets `kernel_pragma = Some(ident)`,
/// emits no errors, and emits no `expected/ignored/unknown` warnings about
/// `#kernel`. Locks the v0.2 expansion of the known-kernel allow-list beyond
/// v0.1's occt-only acceptance.
///
/// Table-driven via a single `#[test]` to avoid byte-for-byte duplication
/// across kernel idents — adding a 5th kernel is a one-line change to the
/// `idents` array. Mirrors the shape of
/// `kernel_pragma_with_occt_sets_kernel_pragma` (kept separate because occt
/// also serves as the v0.1 acceptance fixture).
#[test]
fn kernel_pragma_with_v02_known_idents_set_kernel_pragma() {
    fn assert_v02_kernel_accepted(ident: &str) {
        let source = format!("#kernel({ident})\nstructure S {{ param x : Real }}");
        let module = compile_source(&source);
        assert!(
            errors_only(&module).is_empty(),
            "[#kernel({ident})] unexpected errors: {:?}",
            errors_only(&module)
        );
        assert_eq!(
            module.kernel_pragma,
            Some(ident.to_string()),
            "[#kernel({ident})] expected kernel_pragma Some({ident:?}), got {:?}",
            module.kernel_pragma
        );

        // Filter the diagnostic substring set used to spot bad-shape /
        // unknown-ident warnings on `#kernel`. `deferred` was a v0.1-era
        // wording (the production code no longer emits it on the happy
        // path) — dropped from the filter so this set tracks current
        // diagnostics only.
        let bad_warns: Vec<_> = warnings_only(&module)
            .into_iter()
            .filter(|d| {
                let m = d.message.to_lowercase();
                m.contains("#kernel")
                    && (m.contains("expected") || m.contains("ignored") || m.contains("unknown"))
            })
            .collect();
        assert!(
            bad_warns.is_empty(),
            "[#kernel({ident})] expected no #kernel expected/ignored/unknown warnings, got: {bad_warns:?}",
        );
    }

    for ident in ["manifold", "fidget", "openvdb"] {
        assert_v02_kernel_accepted(ident);
    }
}

/// `#kernel(brep_xyz)` (an unknown kernel ident — not in the v0.2 known set
/// `{fidget, manifold, occt, openvdb}` per PRD §10.8) emits exactly one
/// error-level diagnostic with the literal v0.2 wording, and stores the
/// user-declared name verbatim per the storage-reflects-declared design
/// decision. Mirrors the storage assertion shape of
/// `version_pragma_too_new_number_form_emits_error_with_supported_wording`,
/// which is the analogous non-warning policy for `#version`.
#[test]
fn kernel_pragma_with_unknown_ident_emits_unknown_kernel_error() {
    let module = compile_source("#kernel(brep_xyz)\nstructure S { param x : Real }");

    let kernel_errors: Vec<_> = errors_only(&module)
        .into_iter()
        .filter(|d| {
            d.message
                == "unknown kernel 'brep_xyz'; v0.2 supports {fidget, manifold, occt, openvdb}"
        })
        .collect();
    assert_eq!(
        kernel_errors.len(),
        1,
        "expected exactly 1 unknown-kernel error for #kernel(brep_xyz), got {}: {:?}",
        kernel_errors.len(),
        errors_only(&module)
    );
    // Severity is Error, not Warning — pin via errors_only above.
    assert_eq!(kernel_errors[0].severity, Severity::Error);

    // Storage-reflects-declared: kernel_pragma stores the user-declared
    // ident verbatim, even though validation produced an error. Same policy
    // used for `declared_version` on too-new versions.
    assert_eq!(
        module.kernel_pragma,
        Some("brep_xyz".to_string()),
        "expected kernel_pragma Some(\"brep_xyz\") for #kernel(brep_xyz) (storage reflects declared), got {:?}",
        module.kernel_pragma
    );
}

/// `#kernel(gmsh)` names a registered kernel that is not a `#kernel(...)`
/// target (a mesher), so it gets exactly the unknown-kernel error, worded
/// byte-for-byte as for any other unknown ident.
#[test]
fn kernel_pragma_gmsh_is_rejected_with_the_byte_identical_unknown_kernel_error() {
    let module = compile_source("#kernel(gmsh)\nstructure S { param x : Real }");

    let errors = errors_only(&module);
    assert_eq!(
        errors.len(),
        1,
        "expected exactly 1 error for #kernel(gmsh), got: {errors:?}"
    );
    assert_eq!(errors[0].severity, Severity::Error);
    assert_eq!(
        errors[0].message,
        "unknown kernel 'gmsh'; v0.2 supports {fidget, manifold, occt, openvdb}"
    );
}

/// `#kernel` (no args) emits exactly one warning whose message contains
/// `#kernel`, `expected`, and `occt` (the canonical valid value); zero errors;
/// `kernel_pragma` stays None. Mirrors the no-args branch of
/// `solver_pragma_malformed_args_emit_warning_and_leave_solver_pragma_none`,
/// but PRD §4 explicitly requires zero-args to be a warning, not an error.
#[test]
fn kernel_pragma_with_zero_args_warns_and_leaves_none() {
    let module = compile_source("#kernel\nstructure S { param x : Real }");

    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors for #kernel (no args, must be warning per PRD §4): {:?}",
        errors_only(&module)
    );
    assert!(
        module.kernel_pragma.is_none(),
        "expected kernel_pragma None for malformed #kernel, got {:?}",
        module.kernel_pragma
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            d.message.contains("#kernel")
                && d.message.contains("expected")
                && d.message.contains("occt")
        })
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 warning naming '#kernel' + 'expected' + 'occt' for #kernel (no args), \
         got {}: {:?}",
        warns.len(),
        warnings_only(&module)
    );
}

/// Malformed `#kernel` arg shapes (non-Ident bare values, key-value-first)
/// leave `kernel_pragma` as None, produce zero errors, and emit exactly one
/// warning whose message contains '#kernel' + 'expected' + 'occt'. Mirrors
/// `solver_pragma_malformed_args_emit_warning_and_leave_solver_pragma_none`.
///
/// Note: bare-string `#kernel("occt")` is intentionally NOT accepted — only
/// the Ident form is valid in v0.1, matching PRD §4's `#kernel(<ident>)` shape.
#[test]
fn kernel_pragma_malformed_args_emit_warning_and_leave_kernel_pragma_none() {
    let cases: &[(&str, &str)] = &[
        // (source, label-for-failure-message)
        ("#kernel(42)\nstructure S { param x : Real }", "bare-number"),
        ("#kernel(true)\nstructure S { param x : Real }", "bare-bool"),
        (
            "#kernel(\"occt\")\nstructure S { param x : Real }",
            "bare-string",
        ),
        (
            "#kernel(0.001m)\nstructure S { param x : Real }",
            "bare-quantity",
        ),
        (
            "#kernel(name=\"occt\")\nstructure S { param x : Real }",
            "key-value-first",
        ),
        // Multi-arg shapes whose first element is a bare ident reach the
        // catch-all arm in `apply_kernel_pragma` (the leading-bare-ident
        // single-arg arms above don't match).
        (
            "#kernel(occt, foo)\nstructure S { param x : Real }",
            "multi-arg-bare",
        ),
        (
            "#kernel(occt, name=\"x\")\nstructure S { param x : Real }",
            "multi-arg-keyvalue",
        ),
    ];

    for (source, label) in cases {
        let module = compile_source(source);

        assert!(
            errors_only(&module).is_empty(),
            "[{label}] unexpected errors for malformed #kernel: {:?}",
            errors_only(&module)
        );
        assert!(
            module.kernel_pragma.is_none(),
            "[{label}] expected kernel_pragma None for malformed #kernel, got {:?}",
            module.kernel_pragma
        );

        let warns: Vec<_> = warnings_only(&module)
            .into_iter()
            .filter(|d| {
                d.message.contains("#kernel")
                    && d.message.contains("expected")
                    && d.message.contains("occt")
            })
            .collect();
        assert_eq!(
            warns.len(),
            1,
            "[{label}] expected exactly 1 malformed-#kernel warning mentioning \
             '#kernel' + 'expected' + 'occt', got {}: {:?}",
            warns.len(),
            warnings_only(&module)
        );
    }
}

/// Multiple module-level `#kernel` pragmas: first wins, the second emits
/// exactly one warning indicating it is ignored. Mirrors
/// `multiple_module_level_solver_pragmas_first_wins`.
#[test]
fn multiple_module_level_kernel_pragmas_first_wins() {
    let module = compile_source("#kernel(occt)\n#kernel(occt)\nstructure S { param x : Real }");
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert_eq!(
        module.kernel_pragma,
        Some("occt".to_string()),
        "expected kernel_pragma Some(\"occt\") for first-wins, got {:?}",
        module.kernel_pragma
    );

    let warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| {
            let m = d.message.to_lowercase();
            m.contains("ignored") || m.contains("first wins") || m.contains("subsequent")
        })
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 warning for subsequent #kernel, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Regression: `apply_kernel_pragma` sets `first_seen = true` BEFORE the args
/// match (module_pragmas.rs line 698), which is the *opposite* of
/// `apply_solver_pragma` and `apply_precision_pragma` (both of which set
/// `first_seen = true` only inside their success arms). As a consequence a
/// malformed first `#kernel` (e.g. `#kernel` with no args, or
/// `#kernel(name="occt")` with a key-value arg) still **consumes** the
/// first-wins slot. A subsequent valid `#kernel(occt)` is therefore suppressed
/// under the "subsequent #kernel pragma ignored; first one wins" warning,
/// leaving `module.kernel_pragma = None`.
///
/// This test pins that intentional asymmetry so any future refactor that aligns
/// kernel with solver/precision recovery semantics trips this regression. (See
/// task 2313 reviewer note: "deliberate mirror of the established convention".)
#[test]
fn malformed_first_kernel_blocks_valid_second_first_wins_consumes_slot() {
    let cases: &[(&str, &str)] = &[
        (
            "#kernel\n#kernel(occt)\nstructure S { param x : Real }",
            "zero-arg-first",
        ),
        (
            "#kernel(name=\"occt\")\n#kernel(occt)\nstructure S { param x : Real }",
            "key-value-first",
        ),
    ];

    for (source, label) in cases {
        let module = compile_source(source);

        assert!(
            errors_only(&module).is_empty(),
            "[{label}] expected no errors (both diagnostics are warning-severity), got: {:?}",
            errors_only(&module)
        );

        assert!(
            module.kernel_pragma.is_none(),
            "[{label}] expected kernel_pragma to be None (valid second #kernel(occt) was \
             suppressed by malformed-first consuming the first-wins slot), got: {:?}",
            module.kernel_pragma
        );

        let warns = warnings_only(&module);

        let malformed_warns: Vec<_> = warns
            .iter()
            .copied()
            .filter(|d| d.message == "#kernel: expected #kernel(occt); ignored")
            .collect();
        assert_eq!(
            malformed_warns.len(),
            1,
            "[{label}] expected exactly 1 malformed-first warning \
             \"#kernel: expected #kernel(occt); ignored\", got {}: {:?}",
            malformed_warns.len(),
            warns
        );

        let first_wins_warns: Vec<_> = warns
            .iter()
            .copied()
            .filter(|d| d.message == "subsequent #kernel pragma ignored; first one wins")
            .collect();
        assert_eq!(
            first_wins_warns.len(),
            1,
            "[{label}] expected exactly 1 first-wins warning \
             \"subsequent #kernel pragma ignored; first one wins\", got {}: {:?}",
            first_wins_warns.len(),
            warns
        );

        assert_eq!(
            warns.len(),
            2,
            "[{label}] expected exactly 2 total warnings (no unknown-pragma noise), \
             got {}: {:?}",
            warns.len(),
            warns
        );
    }
}

/// Helper: filter warnings that match the block-level `#kernel` "deferred to
/// v0.2" shape — message contains "#kernel" AND "ignored in v0.1" AND
/// ("v0.2" OR "per-block"). Sibling of `deferred_v02_solver_warnings`.
fn deferred_v02_kernel_warnings(
    module: &reify_compiler::CompiledModule,
) -> Vec<&reify_core::Diagnostic> {
    warnings_only(module)
        .into_iter()
        .filter(|d| {
            d.message.contains("#kernel")
                && d.message.contains("ignored in v0.1")
                && (d.message.contains("v0.2") || d.message.contains("per-block"))
        })
        .collect()
}

/// Block-level `#kernel` on a structure emits exactly one "ignored in v0.1;
/// per-block kernel selection deferred to v0.2" warning, leaves
/// `kernel_pragma` unset, and produces no errors. Pins the four-container
/// invariant alongside the other three block-level tests below.
#[test]
fn block_level_kernel_pragma_on_structure_emits_deferred_warning() {
    let module = compile_source(r#"structure S { #kernel(occt) param x : Real }"#);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.kernel_pragma.is_none(),
        "block-level #kernel must NOT set the module field, got {:?}",
        module.kernel_pragma
    );

    let warns = deferred_v02_kernel_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for structure-level #kernel, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Same deferred-warning behaviour for trait-level `#kernel`.
#[test]
fn block_level_kernel_pragma_on_trait_emits_deferred_warning() {
    let module = compile_source(r#"trait T { #kernel(occt) param x : Real }"#);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.kernel_pragma.is_none(),
        "trait-level #kernel must NOT set the module field, got {:?}",
        module.kernel_pragma
    );

    let warns = deferred_v02_kernel_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for trait-level #kernel, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Same deferred-warning behaviour for purpose-level `#kernel`.
#[test]
fn block_level_kernel_pragma_on_purpose_emits_deferred_warning() {
    let source = r#"
        structure S { param x : Real = 0.0 }
        purpose p(s : Structure) {
            #kernel(occt)
            constraint 1 > 0
        }
    "#;
    let module = compile_source(source);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.kernel_pragma.is_none(),
        "purpose-level #kernel must NOT set the module field, got {:?}",
        module.kernel_pragma
    );

    let warns = deferred_v02_kernel_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for purpose-level #kernel, got {}: {:?}",
        warns.len(),
        warns
    );
}

/// Same deferred-warning behaviour for `constraint def`-level `#kernel`.
#[test]
fn block_level_kernel_pragma_on_constraint_def_emits_deferred_warning() {
    let source = r#"
        constraint def C { #kernel(occt) param x : Real }
    "#;
    let module = compile_source(source);
    assert!(
        errors_only(&module).is_empty(),
        "unexpected errors: {:?}",
        errors_only(&module)
    );
    assert!(
        module.kernel_pragma.is_none(),
        "constraint-def-level #kernel must NOT set the module field, got {:?}",
        module.kernel_pragma
    );

    let warns = deferred_v02_kernel_warnings(&module);
    assert_eq!(
        warns.len(),
        1,
        "expected exactly 1 deferred-to-v0.2 warning for constraint-def-level #kernel, got {}: {:?}",
        warns.len(),
        warns
    );
}

// ── cfg pragma (task α — conditional compilation) ────────────────────────────

/// Well-formed `#cfg` pragmas — `#cfg(target = "linux")` (KeyValue arg),
/// `#cfg(linux)` (Bare-Ident arg), and `#cfg(linux, target = "wasm")`
/// (mixed-shape multi-arg, all args pass the shape check) — produce zero
/// `#cfg`-related diagnostics.
///
/// Expected failure before step-2 impl: `validate_module_pragmas` emits
/// "unknown pragma #cfg" because "cfg" is absent from `MODULE_ONLY_PRAGMAS`.
#[test]
fn cfg_pragma_well_formed_no_unknown_pragma_warning() {
    let cases: &[(&str, &str)] = &[
        (
            r#"#cfg(target = "linux")
structure S { param x : Real }"#,
            "key-value-arg",
        ),
        (
            "#cfg(linux)\nstructure S { param x : Real }",
            "bare-ident-arg",
        ),
        (
            r#"#cfg(linux, target = "wasm")
structure S { param x : Real }"#,
            "mixed-shape-multi-arg",
        ),
    ];

    for (source, label) in cases {
        let module = compile_source(source);

        // No error mentions "#cfg", "unknown pragma", or "E_CFG_MALFORMED".
        let cfg_errors: Vec<_> = errors_only(&module)
            .into_iter()
            .filter(|d| {
                d.message.contains("#cfg")
                    || d.message.contains("unknown pragma")
                    || d.message.contains("E_CFG_MALFORMED")
            })
            .collect();
        assert!(
            cfg_errors.is_empty(),
            "[{label}] unexpected #cfg-related errors: {:?}",
            cfg_errors
        );

        // No warning matches "unknown pragma #cfg".
        let unknown_warns: Vec<_> = warnings_only(&module)
            .into_iter()
            .filter(|d| d.message.contains("unknown pragma #cfg"))
            .collect();
        assert!(
            unknown_warns.is_empty(),
            "[{label}] unexpected 'unknown pragma #cfg' warning: {:?}",
            unknown_warns
        );
    }
}

/// Malformed `#cfg` arg shapes emit exactly one `E_CFG_MALFORMED` Error
/// diagnostic per pragma occurrence and produce no additional errors.
///
/// Shapes covered (one case per row):
/// - no-args: `#cfg` with no arg list at all → `pragma.args.is_empty()`
/// - empty-args: `#cfg()` with empty parens → also `pragma.args.is_empty()`
/// - bare-number, bare-string, bare-bool, bare-quantity: `Bare(non-Ident)` variants
/// - good-then-bare-number: first arg well-formed, second arg malformed → still one error
///
/// Expected failure before step-4 impl: `apply_cfg_pragma` does not yet exist
/// so no E_CFG_MALFORMED is emitted and the `exactly-one` assertion fires.
#[test]
fn cfg_pragma_malformed_args_emit_e_cfg_malformed() {
    let cases: &[(&str, &str)] = &[
        ("#cfg\nstructure S { param x : Real }", "no-args"),
        ("#cfg()\nstructure S { param x : Real }", "empty-args"),
        ("#cfg(42)\nstructure S { param x : Real }", "bare-number"),
        (
            r#"#cfg("linux")
structure S { param x : Real }"#,
            "bare-string",
        ),
        ("#cfg(true)\nstructure S { param x : Real }", "bare-bool"),
        (
            "#cfg(0.001m)\nstructure S { param x : Real }",
            "bare-quantity",
        ),
        // First arg is well-formed (Bare Ident), second is malformed (Bare Number).
        // ANY bad arg triggers one E_CFG_MALFORMED per pragma.
        (
            "#cfg(linux, 42)\nstructure S { param x : Real }",
            "good-then-bare-number",
        ),
    ];

    for (source, label) in cases {
        let module = compile_source(source);

        // Exactly one error whose message contains "E_CFG_MALFORMED" and "#cfg".
        let cfg_errors: Vec<_> = errors_only(&module)
            .into_iter()
            .filter(|d| d.message.contains("E_CFG_MALFORMED") && d.message.contains("#cfg"))
            .collect();
        assert_eq!(
            cfg_errors.len(),
            1,
            "[{label}] expected exactly 1 E_CFG_MALFORMED error, got {}: {:?}",
            cfg_errors.len(),
            errors_only(&module)
        );
    }
}

/// `#cfg` misplaced inside a block-level declaration (e.g. a structure body)
/// emits exactly one "only valid at module level" warning and no
/// `E_CFG_MALFORMED` or "unknown pragma" diagnostics.
///
/// This behavior is inherited for free because `cfg` is in `MODULE_ONLY_PRAGMAS`
/// and `validate_pragmas` treats every `ModuleOnly` pragma on a block with the
/// same warning.  `apply_cfg_pragma` only walks module-level `parsed.pragmas`
/// so no `E_CFG_MALFORMED` fires for a block-scoped `#cfg`.
///
/// This test locks that regression path so a refactor cannot silently drop the
/// misplacement warning or accidentally introduce a spurious malformed-arg error.
#[test]
fn cfg_pragma_block_level_warns_module_only() {
    let source = "structure S { #cfg(linux) param x : Real }";
    let module = compile_source(source);

    // Exactly one warning containing "only valid at module level" and "#cfg".
    let module_only_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("only valid at module level") && d.message.contains("#cfg"))
        .collect();
    assert_eq!(
        module_only_warns.len(),
        1,
        "expected exactly 1 'module-only' warning for block-level #cfg, got {}: {:?}",
        module_only_warns.len(),
        warnings_only(&module)
    );

    // No E_CFG_MALFORMED errors — block-level #cfg does not go through apply_cfg_pragma.
    let malformed_errors: Vec<_> = errors_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("E_CFG_MALFORMED"))
        .collect();
    assert!(
        malformed_errors.is_empty(),
        "unexpected E_CFG_MALFORMED errors for block-level #cfg: {:?}",
        malformed_errors
    );

    // No "unknown pragma #cfg" warning — cfg is now a recognized pragma name.
    let unknown_warns: Vec<_> = warnings_only(&module)
        .into_iter()
        .filter(|d| d.message.contains("unknown pragma #cfg"))
        .collect();
    assert!(
        unknown_warns.is_empty(),
        "unexpected 'unknown pragma #cfg' warning for block-level #cfg: {:?}",
        unknown_warns
    );
}

/// Two malformed `#cfg` pragmas each emit exactly one `E_CFG_MALFORMED` error
/// (total: 2 errors), and a well-formed `#cfg` mixed with a malformed one
/// emits exactly 1 error for the malformed occurrence only.
///
/// Locks the per-occurrence emission contract so an off-by-one in the
/// `apply_cfg_pragma` loop would be caught by the two-malformed case.
#[test]
fn cfg_pragma_multi_occurrence_per_occurrence_error() {
    // Two malformed pragmas → two errors.
    {
        let source = "#cfg(42)\n#cfg(\"linux\")\nstructure S { param x : Real }";
        let module = compile_source(source);
        let cfg_errors: Vec<_> = errors_only(&module)
            .into_iter()
            .filter(|d| d.message.contains("E_CFG_MALFORMED"))
            .collect();
        assert_eq!(
            cfg_errors.len(),
            2,
            "two malformed #cfg pragmas should emit 2 E_CFG_MALFORMED errors, got {}: {:?}",
            cfg_errors.len(),
            errors_only(&module)
        );
    }

    // One well-formed + one malformed → exactly 1 error (only the malformed one).
    {
        let source = "#cfg(linux)\n#cfg(42)\nstructure S { param x : Real }";
        let module = compile_source(source);
        let cfg_errors: Vec<_> = errors_only(&module)
            .into_iter()
            .filter(|d| d.message.contains("E_CFG_MALFORMED"))
            .collect();
        assert_eq!(
            cfg_errors.len(),
            1,
            "one well-formed + one malformed #cfg should emit 1 E_CFG_MALFORMED error, got {}: {:?}",
            cfg_errors.len(),
            errors_only(&module)
        );
    }
}
