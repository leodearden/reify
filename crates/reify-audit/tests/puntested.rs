//! Integration tests for the P-UNTESTED static test-reachability detector.
//!
//! User-observable signal (per task description and
//! `docs/prds/reify-audit-p1-jcodemunch-substrate.md` §4-d):
//!   `cargo test -p reify-audit puntested::tests`
//!
//! Cargo's test filter matches a path-substring against test paths
//! *within* the integration-test binary. To make the substring `puntested::tests`
//! resolve, the file body is wrapped in `mod puntested { mod tests { ... } }` so
//! each test's path becomes `puntested::tests::<name>` — matching the pdead.rs
//! convention.
//!
//! All tests use in-memory rusqlite + MockJCodemunchOps + MockGitOps so they
//! remain hermetic. PUNTESTED is repo-wide (ignores the task corpus and the
//! target), so each context is a bare `AuditContext::new` with no builders.

mod puntested {

use reify_audit::kind::Kind;
use reify_audit::{
    AuditContext, EvidenceRef, MockGitOps, MockJCodemunchOps, Pattern,
    Severity, Subject, UntestedSymbol, puntested,
};
use rusqlite::Connection;
use std::path::PathBuf;

fn untested(
    symbol_id: &str,
    name: &str,
    file: &str,
    reached: bool,
    confidence: f64,
) -> UntestedSymbol {
    untested_at(symbol_id, name, file, 1, reached, confidence)
}

fn untested_at(
    symbol_id: &str,
    name: &str,
    file: &str,
    line: usize,
    reached: bool,
    confidence: f64,
) -> UntestedSymbol {
    UntestedSymbol {
        symbol_id: symbol_id.to_string(),
        name: name.to_string(),
        file: file.to_string(),
        line,
        reached,
        confidence,
    }
}

mod tests {
    use super::*;

    /// Core contract: an unreached symbol above the confidence floor yields
    /// one finding with the correct shape.
    ///
    /// Seeds one UntestedSymbol (reached:false, confidence:0.75) and asserts:
    /// - exactly 1 finding
    /// - pattern == PUntested
    /// - severity == Low
    /// - the finding is about the symbol's file
    /// - summary contains name, file, "0.75", and "not reached"
    /// - evidence is the symbol's line and name in that file
    #[test]
    fn untested_symbol_yields_finding() {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        let git = MockGitOps::new();
        let mut jc = MockJCodemunchOps::new();

        jc.set_untested_symbols(vec![untested_at(
            "reify-core::solver::legacy_relax",
            "legacy_relax",
            "crates/reify-core/src/solver.rs",
            42,
            false,
            0.75,
        )]);

        let ctx = AuditContext::new(PathBuf::from("/tmp/fake-project"), &conn, &git, &jc);

        let findings = puntested::check(&ctx);

        assert_eq!(
            findings.len(),
            1,
            "expected exactly 1 finding; got {:?}",
            findings
        );

        let f = &findings[0];
        assert_eq!(f.pattern(), Pattern::PUntested, "pattern must be PUntested");
        assert_eq!(f.severity(), Severity::Low, "severity must be Low");
        assert_eq!(
            f.subject_key(),
            "crates/reify-core/src/solver.rs",
            "a PUNTESTED finding is about the symbol's file"
        );
        assert_eq!(f.kind(), Kind::PUntested);
        assert_eq!(f.subject(), &Subject::Path("crates/reify-core/src/solver.rs".to_string()));

        assert!(
            f.summary().contains("legacy_relax"),
            "summary must contain symbol name; got: {}",
            f.summary()
        );
        assert!(
            f.summary().contains("crates/reify-core/src/solver.rs"),
            "summary must contain file path; got: {}",
            f.summary()
        );
        assert!(
            f.summary().contains("0.75"),
            "summary must contain confidence '0.75'; got: {}",
            f.summary()
        );
        assert!(
            f.summary().contains("not reached"),
            "summary must contain 'not reached'; got: {}",
            f.summary()
        );

        assert_eq!(
            f.evidence(),
            [EvidenceRef::FileLine {
                path: "crates/reify-core/src/solver.rs".to_string(),
                line: 42,
                symbol: Some("legacy_relax".to_string()),
            }],
            "evidence must be the symbol's line and name in its file"
        );
        assert_eq!(f.line(), Some(42));
        assert_eq!(
            f.summary(),
            "`legacy_relax` in crates/reify-core/src/solver.rs is not reached by any test \
             — confidence 0.75 (static test-reachability, not runtime coverage; advisory)",
            "the summary is the text it was before the finding was located"
        );
    }

    /// A reached symbol (reached:true) must be suppressed even if above the
    /// confidence floor.
    #[test]
    fn reached_symbol_is_suppressed() {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        let git = MockGitOps::new();
        let mut jc = MockJCodemunchOps::new();

        jc.set_untested_symbols(vec![untested(
            "id",
            "reached_fn",
            "crates/reify-x/src/a.rs",
            true,  // reached → must be suppressed
            0.9,
        )]);

        let ctx = AuditContext::new(PathBuf::from("/tmp/fake-project"), &conn, &git, &jc);

        let findings = puntested::check(&ctx);
        assert!(
            findings.is_empty(),
            "reached symbol must yield no findings; got {:?}",
            findings
        );
    }

    /// Default-empty mock yields zero findings.
    #[test]
    fn empty_mock_yields_no_findings() {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        let git = MockGitOps::new();
        let jc = MockJCodemunchOps::new();

        let ctx = AuditContext::new(PathBuf::from("/tmp/fake-project"), &conn, &git, &jc);

        let findings = puntested::check(&ctx);
        assert!(
            findings.is_empty(),
            "empty mock must yield no findings; got {:?}",
            findings
        );
    }

    /// Confidence-floor bracket: a symbol at 0.49 is excluded by the seam's
    /// `>= 0.5` filter; a symbol at 0.51 survives. Pins that check() passes
    /// the 0.5 floor to get_untested_symbols.
    ///
    /// Both symbols are reached:false so the detector would emit a finding for
    /// any symbol the seam returns; the bracket isolates the seam's threshold.
    #[test]
    fn confidence_floor_excludes_below_0_5() {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        let git = MockGitOps::new();
        let mut jc = MockJCodemunchOps::new();

        jc.set_untested_symbols(vec![
            untested("b", "below_fn", "crates/reify-x/src/b.rs", false, 0.49),
            untested("a", "above_fn", "crates/reify-x/src/c.rs", false, 0.51),
        ]);

        let ctx = AuditContext::new(PathBuf::from("/tmp/fake-project"), &conn, &git, &jc);

        let findings = puntested::check(&ctx);

        assert_eq!(
            findings.len(),
            1,
            "expected exactly 1 finding (0.49 dropped by seam at 0.5 floor); got {:?}",
            findings
        );
        assert!(
            findings[0].summary().contains("above_fn"),
            "surviving finding must name the above-floor symbol; got: {}",
            findings[0].summary()
        );
    }

    /// Scope-excludes: stdlib prefix and test paths are suppressed.
    ///
    /// Seeds four above-threshold (confidence 0.9) reached:false UntestedSymbols:
    /// - stdlib: crates/reify-stdlib/src/prelude.rs → excluded
    /// - test dir: crates/reify-x/tests/it.rs → excluded
    /// - _test.rs suffix: crates/reify-x/src/foo_test.rs → excluded
    /// - normal src: crates/reify-x/src/live.rs → survives
    ///
    /// check() must yield exactly ONE finding citing live.rs.
    #[test]
    fn scope_excludes_stdlib_and_test_paths() {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        let git = MockGitOps::new();
        let mut jc = MockJCodemunchOps::new();

        jc.set_untested_symbols(vec![
            untested("s1", "stdlib_sym",   "crates/reify-stdlib/src/prelude.rs", false, 0.9),
            untested("s2", "test_dir_sym", "crates/reify-x/tests/it.rs",         false, 0.9),
            untested("s3", "test_src_sym", "crates/reify-x/src/foo_test.rs",     false, 0.9),
            untested("s4", "live_sym",     "crates/reify-x/src/live.rs",         false, 0.9),
        ]);

        let ctx = AuditContext::new(PathBuf::from("/tmp/fake-project"), &conn, &git, &jc);

        let findings = puntested::check(&ctx);

        assert_eq!(
            findings.len(),
            1,
            "expected exactly 1 finding (stdlib+test paths excluded); got {:?}",
            findings
        );

        assert_eq!(
            findings[0].subject_key(),
            "crates/reify-x/src/live.rs",
            "the surviving finding must be about live.rs; got {:?}",
            findings[0]
        );
    }

    /// A `get_untested_symbols` query that FAILED is not a repo whose every
    /// symbol is tested. PUNTESTED's one query is its whole sweep, so the
    /// failure replaces the run's result with exactly one Low
    /// `PUntestedUnexamined` naming the tool and the failure.
    #[test]
    fn a_failed_untested_symbols_query_reports_puntested_unexamined_not_clean() {
        const TIMEOUT: &str = "read body: timed out reading response";
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        let git = MockGitOps::new();
        let mut jc = MockJCodemunchOps::new();
        jc.fail_untested_symbols(TIMEOUT);

        let ctx = AuditContext::new(PathBuf::from("/tmp/fake-project"), &conn, &git, &jc);

        let findings = puntested::check(&ctx);
        assert_eq!(
            findings.len(),
            1,
            "a failed query must yield exactly one finding; got {findings:?}"
        );
        let f = &findings[0];
        assert_eq!(f.pattern(), Pattern::PUntestedUnexamined, "got {f:?}");
        assert_eq!(f.severity(), Severity::Low, "Low keeps the exit code neutral");
        assert_eq!(f.subject_key(), "", "the failed query is about the whole run; got {f:?}");
        assert_eq!(f.kind(), Kind::PUntestedUnexamined);
        assert_eq!(f.subject(), &Subject::Run);
        for needle in ["get_untested_symbols", TIMEOUT] {
            assert!(
                f.summary().contains(needle),
                "the summary must carry {needle:?} (the failed tool and the \
                 failure); got {:?}",
                f.summary()
            );
        }
    }

} // mod tests

} // mod puntested
