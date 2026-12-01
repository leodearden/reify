//! Pins `examples/best_practices/feature_datum_as_op_arg.ri` on a realizing
//! surface. Its claims are constraints, which a kernel-less engine can only
//! report indeterminate, so this build is what holds the exemplar true.

use reify_core::Severity;
use reify_ir::Satisfaction;

use super::fixture_scaffolding::{assert_realized, compile_and_build_with_occt};

const FIXTURE: &str = "best_practices/feature_datum_as_op_arg.ri";
const ENTITY: &str = "FeatureDatumAsOpArg";

/// The exemplar's constraints: the inline and let-bound patterns have equal
/// volumes, so do the inline and let-bound mirrors, the ring clears the
/// keep-out (`not ring_fouls`), each inline twin meets the block (`seam_gap`
/// and `seam_gap_inline` under 0.001mm), and `n_pegs > 2`.
const EXPECTED_CONSTRAINT_COUNT: usize = 6;

#[test]
fn feature_datum_as_op_arg_builds_every_form_and_satisfies_its_constraints() {
    let path = reify_test_support::examples_corpus::examples_dir().join(FIXTURE);
    let what = format!("examples/{FIXTURE}");
    let Some(result) = compile_and_build_with_occt(&path, &what) else {
        return;
    };

    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "{what} must build with no error; got {errors:#?}"
    );
    for member in ["ring", "ring_let", "twin", "twin_inline", "twin_let"] {
        assert_realized(&result, ENTITY, member);
    }
    assert_eq!(
        result.constraint_results.len(),
        EXPECTED_CONSTRAINT_COUNT,
        "{:#?}",
        result.constraint_results
    );
    let unsatisfied: Vec<_> = result
        .constraint_results
        .iter()
        .filter(|entry| entry.satisfaction != Satisfaction::Satisfied)
        .collect();
    assert!(
        unsatisfied.is_empty(),
        "every {ENTITY} constraint must be Satisfied on a realizing surface; got {unsatisfied:#?}"
    );
}
