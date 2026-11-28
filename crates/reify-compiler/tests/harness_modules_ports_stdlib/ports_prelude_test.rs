//! `Port`, `Directionality` and refining port traits (e.g. `RotaryPort`) are
//! pub names of `std.ports` / `std.ports.mechanical`, visible only through
//! those imports. Spec §7.6's implicit prelude, under which they resolved with
//! no import, is retired by NS-V1 (docs/prds/v0_6/stdlib-namespace.md).
//!
//! The witness is `examples/stdlib/ports_prelude.ri`, compiled strictly as
//! `reify check` compiles it: with its std imports it is clean, and with them
//! removed each of the three names draws `E_STD_NAME_NOT_IMPORTED`.

use reify_compiler::EntityKind;
use reify_core::{DiagnosticCode, Severity};
use reify_test_support::strict_compile;

/// The committed example compiles clean and declares `PreludeCoupling`; the
/// same source without its `import std.` lines names the missing module for
/// every ports name it uses.
#[test]
fn ports_names_resolve_only_through_the_files_std_imports() {
    let example_path = reify_test_support::examples_corpus::examples_dir()
        .join("stdlib/ports_prelude.ri")
        .canonicalize()
        .expect("examples/stdlib/ports_prelude.ri should exist on disk");

    let program = strict_compile::compile_entry_file(&example_path)
        .expect("examples/stdlib/ports_prelude.ri should parse");
    let entry = program.entry();
    let errors: Vec<_> = entry
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "examples/stdlib/ports_prelude.ri should compile strictly without errors; got: {errors:?}"
    );
    assert!(
        entry
            .templates
            .iter()
            .any(|t| t.name == "PreludeCoupling" && t.entity_kind == EntityKind::Structure),
        "examples/stdlib/ports_prelude.ri should declare \
         'structure def PreludeCoupling<D: RotaryPort, N: Port>'; found templates: {:?}",
        entry
            .templates
            .iter()
            .map(|t| (&t.name, &t.entity_kind))
            .collect::<Vec<_>>()
    );

    let source = std::fs::read_to_string(&example_path)
        .expect("failed to read examples/stdlib/ports_prelude.ri");
    let without_std_imports: String = source
        .lines()
        .filter(|line| !line.starts_with("import std."))
        .map(|line| format!("{line}\n"))
        .collect();
    let stripped = strict_compile::compile_entry_source(&example_path, &without_std_imports)
        .expect("ports_prelude.ri without its std imports should still parse");
    let not_imported: Vec<&str> = stripped
        .entry()
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::StdNameNotImported))
        .map(|d| d.message.as_str())
        .collect();

    for (name, module) in [
        ("Port", "std.ports"),
        ("RotaryPort", "std.ports.mechanical"),
        ("Directionality", "std.ports"),
    ] {
        let quoted = format!("'{name}'");
        let fixit = format!("`import {module}`");
        assert!(
            not_imported
                .iter()
                .any(|message| message.contains(&quoted) && message.contains(&fixit)),
            "without its std imports, ports_prelude.ri should draw E_STD_NAME_NOT_IMPORTED \
             for {quoted} naming {fixit}; E_STD_NAME_NOT_IMPORTED messages: {not_imported:#?}"
        );
    }
}
