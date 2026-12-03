//! A file-backed document that imports a sibling module is diagnosed as a
//! program: the import resolves from the entry file's directory, and the
//! entry's text comes from the editor buffer (`main.ri` is never written).

use std::path::Path;

use reify_compiler::cfg::CfgSet;
use reify_constraints::SimpleConstraintChecker;
use reify_core::{ModulePath, ValueCellId};
use reify_ir::{Satisfaction, Value};
use tower_lsp::lsp_types::{DiagnosticSeverity, Range, Url};

use crate::diagnostics::{
    DiagnosticsResult, EvalState, compute_diagnostics_with_state, constraint_violated_message,
};

const PULLEY_10MM: &str =
    "module parts\npub structure def Pulley {\n    param d : Length = 10mm\n}\n";

fn entry_uri(dir: &Path) -> Url {
    Url::from_file_path(dir.join("main.ri")).expect("absolute path")
}

fn diagnose(dir: &Path, entry_source: &str) -> DiagnosticsResult {
    compute_diagnostics_with_state(&mut EvalState::new(), entry_source, &entry_uri(dir))
}

fn messages(result: &DiagnosticsResult) -> Vec<&str> {
    result
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect()
}

#[test]
fn importing_entry_has_no_false_unknown_structure() {
    let guard = reify_test_support::prefixed_tempdir("reify-lsp-multifile-");
    std::fs::write(guard.path().join("parts.ri"), PULLEY_10MM).expect("write parts.ri");
    let entry = "module main\nimport parts\nstructure def Rig {\n    sub p = Pulley()\n    constraint p.d > 5mm\n}\n";

    let result = diagnose(guard.path(), entry);

    for message in messages(&result) {
        assert!(
            !message.contains("references unknown structure")
                && !message.contains("not resolved by this entry point"),
            "the import must resolve, got {message:?}"
        );
    }
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Some(DiagnosticSeverity::ERROR))
        .collect();
    assert!(errors.is_empty(), "expected no errors, got {errors:?}");
    let check = result.check_result.as_ref().expect("eval ran");
    assert!(
        check
            .constraint_results
            .iter()
            .any(|e| e.id.entity == "Rig" && e.satisfaction == Satisfaction::Satisfied),
        "the Rig constraint over the imported Pulley's param must be satisfied, got {:?}",
        check.constraint_results
    );
}

#[test]
fn missing_import_of_file_backed_entry_is_reported_as_unresolvable() {
    let guard = reify_test_support::prefixed_tempdir("reify-lsp-multifile-");
    let entry = "module main\nimport ghost\nstructure def Rig {\n    param x : Length = 1mm\n}\n";

    let result = diagnose(guard.path(), entry);

    assert!(
        result.diagnostics.iter().any(|d| {
            d.severity == Some(DiagnosticSeverity::ERROR)
                && d.message.contains("ghost")
                && d.message.contains("not found")
        }),
        "expected an Error naming the unresolvable `ghost`, got {:?}",
        messages(&result)
    );
}

fn violation_range(result: &DiagnosticsResult, entity: &str) -> Vec<Range> {
    let check = result.check_result.as_ref().expect("eval ran");
    let violated: Vec<_> = check
        .constraint_results
        .iter()
        .filter(|e| e.id.entity == entity && e.satisfaction == Satisfaction::Violated)
        .collect();
    assert!(
        !violated.is_empty(),
        "expected a violated {entity} constraint, got {:?}",
        check.constraint_results
    );
    violated
        .into_iter()
        .map(|entry| {
            let message = constraint_violated_message(entry);
            result
                .diagnostics
                .iter()
                .find(|d| d.message == message)
                .unwrap_or_else(|| panic!("no published {message:?}, got {:?}", messages(result)))
                .range
        })
        .collect()
}

/// An imported template's span indexes its own file, so its violation is
/// published unanchored rather than at an arbitrary spot in the entry.
#[test]
fn imported_template_violation_is_not_mislocated_in_the_entry() {
    let guard = reify_test_support::prefixed_tempdir("reify-lsp-multifile-");
    std::fs::write(
        guard.path().join("parts.ri"),
        "module parts\npub structure def Pulley {\n    param d : Length = 1mm\n    constraint d > 5mm\n}\n",
    )
    .expect("write parts.ri");
    // Padding puts the byte offsets of Pulley's constraint in parts.ri inside
    // the entry's text, so a mislocated range would be visible, not clamped.
    let padding = "// padding line\n".repeat(8);
    let entry = format!(
        "{padding}module main\nimport parts\nstructure def Rig {{\n    sub p = Pulley()\n    constraint p.d > 5mm\n}}\n"
    );
    let rig_constraint_line = entry
        .lines()
        .position(|line| line.contains("constraint p.d"))
        .expect("Rig constraint line") as u32;

    let result = diagnose(guard.path(), &entry);

    for range in violation_range(&result, "Pulley") {
        assert_eq!(
            range,
            Range::default(),
            "Pulley's violation must be unanchored"
        );
    }
    for range in violation_range(&result, "Rig") {
        assert_ne!(range, Range::default());
        assert_eq!(range.start.line, rig_constraint_line);
    }
}

/// The document is evaluated as the program it compiles to, so a `let`
/// calling an imported `pub fn` dispatches to it.
#[test]
fn an_imported_pub_function_is_dispatched() {
    let guard = reify_test_support::prefixed_tempdir("reify-lsp-multifile-");
    std::fs::write(
        guard.path().join("mathlib.ri"),
        "module mathlib\npub fn double_it(x: Real) -> Real {\n    x * 2\n}\n",
    )
    .expect("write mathlib.ri");
    let entry =
        "module main\nimport mathlib\nstructure def Calc {\n    let y = double_it(21.0)\n}\n";

    let result = diagnose(guard.path(), entry);

    let check = result.check_result.as_ref().expect("eval ran");
    let y = check.values.get(&ValueCellId::new("Calc", "y"));
    assert_eq!(
        y.and_then(Value::as_f64),
        Some(42.0),
        "Calc.y must be mathlib.double_it(21.0), got {y:?}; diagnostics {:?}",
        messages(&result)
    );
    for message in messages(&result) {
        assert!(
            !message.contains("double_it") && !message.contains("undef"),
            "the imported call must evaluate cleanly, got {message:?}"
        );
    }
}

fn rig_satisfaction(result: &DiagnosticsResult) -> Satisfaction {
    let check = result.check_result.as_ref().expect("eval ran");
    check
        .constraint_results
        .iter()
        .find(|e| e.id.entity == "Rig")
        .unwrap_or_else(|| panic!("no Rig constraint, got {:?}", check.constraint_results))
        .satisfaction
}

/// The warm-eval path is taken only when the document's eval-cache key is
/// unchanged, so an import edited on disk must change the key even when the
/// entry's text does not.
#[test]
fn editing_an_import_with_unchanged_entry_text_re_evaluates() {
    let guard = reify_test_support::prefixed_tempdir("reify-lsp-multifile-");
    let parts = guard.path().join("parts.ri");
    std::fs::write(&parts, PULLEY_10MM).expect("write parts.ri");
    let entry = "module main\nimport parts\nstructure def Rig {\n    sub p = Pulley()\n    constraint p.d > 5mm\n}\n";
    let uri = entry_uri(guard.path());
    let mut state = EvalState::new();

    let before = compute_diagnostics_with_state(&mut state, entry, &uri);
    let key_before = state.last_content_hash();
    assert!(
        !messages(&before).iter().any(|m| m.contains("violated")),
        "a 10mm pulley satisfies the Rig constraint, got {:?}",
        messages(&before)
    );

    std::fs::write(
        &parts,
        "module parts\npub structure def Pulley {\n    param d : Length = 1mm\n}\n",
    )
    .expect("rewrite parts.ri");
    let after = compute_diagnostics_with_state(&mut state, entry, &uri);

    assert_eq!(rig_satisfaction(&after), Satisfaction::Violated);
    assert_eq!(violation_range(&after, "Rig").len(), 1);
    assert_ne!(state.last_content_hash(), key_before);
}

#[test]
fn an_import_free_document_keeps_the_module_content_hash_as_its_key() {
    let guard = reify_test_support::prefixed_tempdir("reify-lsp-multifile-");
    let source = "module solo\nstructure def Plate {\n    param w : Length = 10mm\n}\n";
    let uri = Url::from_file_path(guard.path().join("solo.ri")).expect("absolute path");
    let mut state = EvalState::new();

    compute_diagnostics_with_state(&mut state, source, &uri);

    let single_file = reify_compiler::program::compile_single_file(
        &reify_compiler::parse_with_stdlib(source, ModulePath::single("solo")),
        &reify_compiler::cfg::CfgSet::host_default(),
        &SimpleConstraintChecker,
    );
    assert_eq!(state.last_content_hash(), Some(single_file.content_hash));
}

const PULLEY_PARTS: &str = "module parts\npub structure def Pulley {\n    param x : Real\n}\n";

/// `Pulley` is referenced in type position, so an import gated out leaves it
/// an unknown type, a hard Error, as in reify-cli's `cli_check_cfg.rs`.
const FEATURE_GATED_ENTRY: &str = "module main\n#cfg(feature = \"pulleys\")\nimport parts\n\nstructure def Rig {\n    param marker : Pulley\n}\n";

fn errors_naming(result: &DiagnosticsResult, name: &str) -> Vec<String> {
    result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Some(DiagnosticSeverity::ERROR) && d.message.contains(name))
        .map(|d| d.message.clone())
        .collect()
}

#[test]
fn a_cfg_gated_import_is_followed_only_under_the_eval_states_cfg() {
    let guard = reify_test_support::prefixed_tempdir("reify-lsp-multifile-");
    std::fs::write(guard.path().join("parts.ri"), PULLEY_PARTS).expect("write parts.ri");
    let uri = entry_uri(guard.path());

    let host_default =
        compute_diagnostics_with_state(&mut EvalState::new(), FEATURE_GATED_ENTRY, &uri);
    assert!(
        !errors_naming(&host_default, "Pulley").is_empty(),
        "under the host default the gated import is inert, so Pulley must be unknown, got {:?}",
        messages(&host_default)
    );

    let cfg = CfgSet::from_args(["feature=pulleys"]).expect("valid cfg");
    let selected =
        compute_diagnostics_with_state(&mut EvalState::with_session_cfg(cfg), FEATURE_GATED_ENTRY, &uri);
    let errors: Vec<_> = selected
        .diagnostics
        .iter()
        .filter(|d| d.severity == Some(DiagnosticSeverity::ERROR))
        .collect();
    assert!(
        errors.is_empty(),
        "under feature=pulleys the import is live, expected no errors, got {errors:?}"
    );
}
