//! The edge-class selectors `top_edges`, `bottom_edges`, `vertical_edges`,
//! `concave_edges` and `convex_edges` (task #5202) take a solid and an optional
//! `tol`. Both call forms are typed `Selector(Edge)`, and `tol` is an `Angle`
//! slot, so a length there is one static `ArgTypeMismatch`.

use reify_core::ty::SelectorKind;
use reify_core::{Diagnostic, DiagnosticCode, Severity, Type};
use reify_test_support::{compile_source_with_stdlib, errors_only, get_let_expr_in};

const EDGE_CLASS_SELECTORS: &[&str] = &[
    "top_edges",
    "bottom_edges",
    "vertical_edges",
    "concave_edges",
    "convex_edges",
];

const STRUCTURE: &str = "EdgeClasses";

/// A structure holding a box `b` followed by `lines`.
fn box_source(lines: &[String]) -> String {
    let mut body = String::from("    let b = box(10mm, 10mm, 10mm)\n");
    for line in lines {
        body.push_str("    ");
        body.push_str(line);
        body.push('\n');
    }
    format!("structure def {STRUCTURE} {{\n{body}}}\n")
}

fn errors_of(module: &reify_compiler::CompiledModule) -> Vec<Diagnostic> {
    errors_only(module).into_iter().cloned().collect()
}

#[test]
fn both_arities_compile_clean_and_are_typed_edge_selectors() {
    for name in EDGE_CLASS_SELECTORS {
        let lines = [
            format!("let s1 = {name}(b)"),
            "let tol = 2deg".to_string(),
            format!("let s2 = {name}(b, tol)"),
        ];
        let module = compile_source_with_stdlib(&box_source(&lines));
        let errors = errors_of(&module);
        assert!(
            errors.is_empty(),
            "{name}: both forms must check clean, got {errors:?}"
        );
        for cell in ["s1", "s2"] {
            assert_eq!(
                get_let_expr_in(&module, STRUCTURE, cell).result_type,
                Type::Selector(SelectorKind::Edge),
                "{name}: `{cell}` must be typed Selector(Edge)"
            );
        }
    }
}

#[test]
fn a_length_at_the_tol_slot_is_one_angle_mismatch() {
    for name in EDGE_CLASS_SELECTORS {
        let line = format!("let bad = {name}(b, 5mm)");
        let errors = errors_of(&compile_source_with_stdlib(&box_source(
            std::slice::from_ref(&line),
        )));
        assert_eq!(
            errors.len(),
            1,
            "{line}: expected one Error, got {errors:?}"
        );
        let diagnostic = &errors[0];
        assert_eq!(
            diagnostic.code,
            Some(DiagnosticCode::ArgTypeMismatch),
            "{line}: {diagnostic:?}"
        );
        assert_eq!(
            diagnostic.severity,
            Severity::Error,
            "{line}: {diagnostic:?}"
        );
        let prefix = format!("{name}: tol argument expects Angle");
        assert!(
            diagnostic.message.starts_with(&prefix),
            "{line}: expected a message starting {prefix:?}: {:?}",
            diagnostic.message
        );
    }
}
