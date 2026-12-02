//! Adoption-ratchet host for reify-constraints (PRD
//! `docs/prds/v0_6/solver-crates-layering.md` D15, D20, BT14).
//!
//! Each row counts the inline copies of a primitive that a later leaf extracts,
//! and the count must equal the row's committed baseline. The engine, its
//! self-tests and the contract this host keeps are
//! `reify_test_support::adoption_ratchet`.

use reify_test_support::adoption_ratchet::{self, Host, Measure, Pattern, Ratchet, TEST_ITEMS};
use reify_test_support::test_package;

fn host() -> Host {
    Host {
        crate_root: test_package::manifest_dir()
            .to_str()
            .expect("the crate root is UTF-8"),
        file: file!(),
        path_in_crate: "tests/adoption_ratchets.rs",
        decision: "docs/prds/v0_6/solver-crates-layering.md D15, D20",
    }
}

const SRC: &[&str] = &["src/"];

const ORIENTATION_EXEMPT_AND_TEST_ITEMS: &[&str] = &[
    TEST_ITEMS[0],
    "pub(super) fn order_holds",
    "fn comparison_violation",
    "fn settled_edge",
];
const SIGNED_TERM_EXPR_AND_TEST_ITEMS: &[&str] = &[TEST_ITEMS[0], "fn signed_term_expr"];

const RATCHETS: &[Ratchet] = &[
    // Needle `BinOp::Gt =>` matches both a combined `BinOp::Ge | BinOp::Gt =>`
    // arm and a separate `BinOp::Gt =>` arm anywhere under src/, hc4.rs and
    // interval.rs included. The three skipped fns compare f64 values or map
    // strictness, not operand orientation. A skip matches an item's header,
    // visibility included, in every file under src/, so each names one item:
    // solver/residual.rs's order_holds and comparison_violation, and
    // solver/derive.rs's LeafProbe::settled_edge. A textual proxy: a
    // `BinOp::Gt | BinOp::Ge =>` spelling escapes it.
    Ratchet {
        name: "ge-gt-orientation-arms",
        home: "InequalityLeaf::of in src/inequality.rs (solver-crates-layering D15, leaf ν)",
        baseline: 1,
        measure: Measure::Occurrences(Pattern {
            skip_items: ORIENTATION_EXEMPT_AND_TEST_ITEMS,
            ..Pattern::production(
                "BinOp::Gt =>",
                SRC,
                "BinOp::Gt => (Comparison::AtLeast, true),",
            )
        }),
    },
    // Production src/ only, so cpsat's in-src #[cfg(test)] oracle `expected`
    // stays independent of the helper (R2). registry.rs's signed_term_expr
    // builds a negated expression, a different operation, so it is skipped.
    Ratchet {
        name: "weight-sigma-fold-sites",
        home: "signed_term_contribution in src/predicates.rs (solver-crates-layering D15, leaf ν)",
        baseline: 1,
        measure: Measure::Occurrences(Pattern {
            skip_items: SIGNED_TERM_EXPR_AND_TEST_ITEMS,
            ..Pattern::production(
                "ObjectiveSense::Maximize =>",
                SRC,
                "ObjectiveSense::Maximize => acc -= term.weight * v,",
            )
        }),
    },
];

#[test]
fn every_row_flags_and_clears_its_seeded_copies() {
    adoption_ratchet::assert_seeded_self_tests(RATCHETS, &host())
}

#[test]
fn every_ratchet_row_holds_at_its_committed_baseline() {
    adoption_ratchet::assert_crate_tree_at_baselines(RATCHETS, &host())
}
