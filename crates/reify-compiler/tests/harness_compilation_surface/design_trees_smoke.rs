//! Every `.ri` in the in-repo design trees (`prj/`, `designs/`) compiles
//! strictly, as `reify check` compiles it ([`strict_compile`]), with no
//! Error-severity diagnostics. `reify check` itself cannot be this gate: it
//! also evaluates geometry, and segfaults in OCCT on `prj/printer_v01/printer.ri`.

use reify_core::Severity;
use reify_test_support::examples_corpus::{discover_ri_files, relative_to};
use reify_test_support::strict_compile;
use reify_test_support::workspace_root::workspace_root;

/// The design-tree roots, relative to the workspace root.
const DESIGN_TREE_ROOTS: &[&str] = &["prj", "designs"];

/// Discovery-regression TRIPWIRE, NOT a corpus-size target: catches a walk
/// bug, a moved root, or a refactor that stops [`discover_ri_files`] from
/// recursing. Lower it if the design trees are ever intentionally trimmed.
const MIN_DESIGN_TREE_RI_FILES: usize = 12;

#[test]
fn every_design_tree_file_compiles_strict() {
    let root = workspace_root();
    let paths: Vec<_> = DESIGN_TREE_ROOTS
        .iter()
        .flat_map(|tree| discover_ri_files(&root.join(tree)))
        .collect();
    assert!(
        paths.len() >= MIN_DESIGN_TREE_RI_FILES,
        "design_trees_smoke discovered only {} .ri files under {DESIGN_TREE_ROOTS:?}, below \
         the MIN_DESIGN_TREE_RI_FILES floor of {MIN_DESIGN_TREE_RI_FILES} — did a root move, or \
         did discover_ri_files() stop recursing?",
        paths.len()
    );

    let mut failures: Vec<String> = Vec::new();
    for path in &paths {
        let errors: Vec<String> = match strict_compile::compile_entry_file(path) {
            Err(parse_errors) => parse_errors,
            Ok(program) => program
                .entry()
                .diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Error)
                .map(|d| d.message.clone())
                .collect(),
        };
        if !errors.is_empty() {
            failures.push(format!(
                "=== {} ===\n{}",
                relative_to(root, path),
                errors.join("\n")
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "design_trees_smoke: {} of {} design-tree files do not compile strictly:\n\n{}\n\n\
         A missing std import is fixed by running `reify fix --imports <file>` and committing \
         the result.",
        failures.len(),
        paths.len(),
        failures.join("\n\n")
    );
}
