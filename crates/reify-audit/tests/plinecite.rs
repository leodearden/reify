//! Integration tests for the PLINECITE hard line-cite detector
//! (`plinecite::check`).
//!
//! - **Hermetic fixture trees** — a tempdir as `project_root` and a handed
//!   `TrackedFiles` listing naming what is tracked; `check()` reads real
//!   content from disk. Every verdict is pinned here, never against the real
//!   tree.
//! - **CLI** — the real binary over a staged fixture repo, proving the lane is
//!   reachable by `--pattern PLINECITE` and exit-neutral (report-only).
//! - **Real tree** — a well-formedness smoke over `check()`. No count is
//!   pinned: the residual is debt meant to shrink, so a count is a time bomb
//!   on every crate's comments.

use reify_audit::plinecite_baseline::{BASELINE_HEADER, CiteRow, parse_baseline, render_baseline};
use reify_audit::ratchet_ledger::Ledger;
use reify_audit::{
    AuditContext, EvidenceRef, Finding, GitMethod, GitOps, MockGitOps, MockJCodemunchOps, Pattern,
    RealGitOps, Severity, TrackedFiles,
};
use rusqlite::Connection;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn write_file(root: &Path, path: &str, content: &str) {
    let full = root.join(path);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent).expect("create_dir_all");
    }
    std::fs::write(&full, content).expect("write_file");
}

fn repo_root() -> PathBuf {
    reify_test_support::workspace_root::workspace_root()
        .canonicalize()
        .expect("canonicalize repo root")
}

struct Harness {
    conn: Connection,
    git: MockGitOps,
    jc: MockJCodemunchOps,
    tracked: TrackedFiles,
}

impl Harness {
    fn new(tracked: &[&str]) -> Self {
        Self {
            conn: Connection::open_in_memory().expect("in-memory sqlite"),
            git: MockGitOps::new(),
            jc: MockJCodemunchOps::new(),
            tracked: TrackedFiles::new(tracked.iter().map(|p| p.to_string()).collect())
                .expect("a listing is never empty: track an out-of-scope file instead"),
        }
    }

    fn ctx(&self, root: &Path) -> AuditContext<'_> {
        AuditContext::new(root.to_path_buf(), &self.conn, &self.git, &self.jc)
    }
}

/// Write `files` under a fresh tempdir, track `tracked` of them, run `check()`.
fn check_fixture(files: &[(&str, &str)], tracked: &[&str]) -> Vec<Finding> {
    let dir = tempfile::tempdir().expect("tempdir");
    for (path, content) in files {
        write_file(dir.path(), path, content);
    }
    let harness = Harness::new(tracked);
    reify_audit::plinecite::check(&harness.ctx(dir.path()), &harness.tracked)
}

/// The committed ledger's path: the handle of every finding about the tree
/// as a whole rather than about one citing line.
const LEDGER: &str = "crates/reify-audit/plinecite-baseline.txt";

const STDLIB: &str = "crates/reify-compiler/stdlib/a.ri";
const OTHER_STDLIB: &str = "crates/reify-compiler/stdlib/b.ri";
const NESTED_STDLIB: &str = "crates/reify-compiler/stdlib/sub/x.ri";
/// A tracked in-scope file with no cite, so a fixture asserting "nothing
/// reported" is not instead reporting an empty scope.
const CLEAN_STDLIB: &str = "crates/reify-compiler/stdlib/clean.ri";
const CLEAN: &str = "// no line cite here\nstructure Clean {}\n";

const CITING: &str = "structure S {}\n// header\n// see cache.rs:617-621 for the rule\n";

fn category(f: &Finding) -> &'static str {
    f.kind().token()
}

/// The handle before the ` — ` that opens the rest of the detail. An
/// esc-anchored cite holds a space, so the first whitespace token is not it.
fn name(f: &Finding) -> &str {
    let detail = f.detail();
    detail.split_once(" — ").map(|(n, _)| n).unwrap_or(detail)
}

fn names_in(findings: &[Finding], wanted: &str) -> Vec<String> {
    findings
        .iter()
        .filter(|f| category(f) == wanted)
        .map(|f| name(f).to_string())
        .collect()
}

fn file_line(path: &str, line: usize, symbol: Option<&str>) -> EvidenceRef {
    EvidenceRef::FileLine {
        path: path.to_string(),
        line,
        symbol: symbol.map(str::to_string),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// v1 — the stdlib pilot
// ─────────────────────────────────────────────────────────────────────────────

#[test]
fn a_comment_cite_in_a_tracked_stdlib_file_is_one_medium_line_cite() {
    let findings = check_fixture(&[(STDLIB, CITING)], &[STDLIB]);
    assert_eq!(findings.len(), 1, "exactly one finding; got {findings:#?}");
    let f = &findings[0];
    assert_eq!(f.pattern(), Pattern::PLineCite);
    assert_eq!(f.severity(), Severity::Medium, "PLINECITE is report-only");
    assert_eq!(f.subject_key(), STDLIB);
    assert!(
        f.summary().starts_with("line-cite: cache.rs:617 — "),
        "summary carries the category prefix and the cite: {}",
        f.summary()
    );
    assert!(
        f.summary().contains(&format!("{STDLIB}:3")),
        "summary names the citing line: {}",
        f.summary()
    );
    assert_eq!(
        f.evidence(),
        vec![file_line(STDLIB, 3, Some("cache.rs:617"))],
        "the cite is the structured handle, not summary prose"
    );
}

#[test]
fn a_nested_stdlib_file_is_in_scope() {
    let findings = check_fixture(&[(NESTED_STDLIB, CITING)], &[NESTED_STDLIB]);
    assert_eq!(names_in(&findings, "line-cite"), vec!["cache.rs:617"]);
    assert_eq!(findings[0].subject_key(), NESTED_STDLIB);
}

#[test]
fn cites_on_code_lines_and_in_string_literals_are_not_reported() {
    let code = "param p = 1 // cache.rs:12\nassert(ok, \"see cache.rs:13\")\n";
    let findings = check_fixture(&[(STDLIB, code)], &[STDLIB]);
    assert!(
        findings.is_empty(),
        "only comment-leading lines are in grammar; got {findings:#?}"
    );
}

#[test]
fn untracked_and_out_of_scope_files_are_not_scanned() {
    let out_of_scope = [
        "docs/notes/n.md",
        "crates/reify-compiler/src/a.ri",
        "crates/reify-compiler/stdlib.ri",
        "crates/reify-eval/tests/t.rs",
    ];
    let mut files: Vec<(&str, &str)> = out_of_scope.iter().map(|p| (*p, CITING)).collect();
    files.push((STDLIB, CITING));
    files.push((CLEAN_STDLIB, CLEAN));
    let mut tracked = out_of_scope.to_vec();
    tracked.push(CLEAN_STDLIB);

    let findings = check_fixture(&files, &tracked);
    assert!(
        findings.is_empty(),
        "an untracked stdlib file and tracked out-of-scope files are never \
         scanned; got {findings:#?}"
    );
}

#[test]
fn a_repeated_cite_is_one_finding_at_its_first_line() {
    let content = "// see a.rs:1\n// again a.rs:1\n// and b.rs:2\n";
    let findings = check_fixture(
        &[(STDLIB, content), (OTHER_STDLIB, "// see a.rs:1\n")],
        &[STDLIB, OTHER_STDLIB],
    );
    let evidence: Vec<&EvidenceRef> = findings.iter().flat_map(|f| f.evidence()).collect();
    assert_eq!(
        evidence,
        vec![
            &file_line(STDLIB, 1, Some("a.rs:1")),
            &file_line(OTHER_STDLIB, 1, Some("a.rs:1")),
            &file_line(STDLIB, 3, Some("b.rs:2")),
        ],
        "one finding per (file, cite), at its first line; got {findings:#?}"
    );
}

#[test]
fn a_reasoned_allow_marker_exempts_its_line() {
    let content = "// see a.rs:1 plinecite:allow — dated evidence\n";
    let findings = check_fixture(&[(STDLIB, content)], &[STDLIB]);
    assert!(findings.is_empty(), "got {findings:#?}");
}

#[test]
fn a_reasonless_allow_marker_is_reported_and_exempts_nothing() {
    let content = "// first line\n// see a.rs:2 plinecite:allow\n";
    let findings = check_fixture(&[(STDLIB, content)], &[STDLIB]);
    let missing: Vec<&Finding> = findings
        .iter()
        .filter(|f| category(f) == "allow-missing-reason")
        .collect();
    assert_eq!(missing.len(), 1, "got {findings:#?}");
    assert_eq!(name(missing[0]), format!("{STDLIB}:2"));
    assert_eq!(missing[0].evidence(), vec![file_line(STDLIB, 2, None)]);
    assert_eq!(
        names_in(&findings, "line-cite"),
        vec!["a.rs:2"],
        "a reasonless marker does not exempt the cite on its line"
    );
}

#[test]
fn an_empty_scope_is_one_scope_empty_finding_never_a_clean_run() {
    for tracked in [vec!["docs/notes/n.md"], vec!["README.md"]] {
        let findings = check_fixture(&[("docs/notes/n.md", CITING)], &tracked);
        assert_eq!(findings.len(), 1, "tracked {tracked:?}; got {findings:#?}");
        let f = &findings[0];
        assert_eq!(category(f), "scope-empty", "{f:#?}");
        assert_eq!(f.pattern(), Pattern::PLineCite);
        assert_eq!(f.severity(), Severity::Medium);
        assert_eq!(f.subject_key(), LEDGER);
        assert_eq!(
            f.evidence(),
            vec![EvidenceRef::File {
                path: LEDGER.to_string()
            }]
        );
    }
}

#[test]
fn findings_are_sorted_by_category_name_path_and_deterministic() {
    let content = "// see z.rs:9\n// see a.rs:1 plinecite:allow\n// see m.ri:5\n";
    let files = [(STDLIB, content), (OTHER_STDLIB, content)];
    let tracked = [STDLIB, OTHER_STDLIB];
    let first = check_fixture(&files, &tracked);
    let second = check_fixture(&files, &tracked);
    assert_eq!(first, second, "two runs over one tree agree");

    let keys: Vec<(&str, &str, &str)> = first
        .iter()
        .map(|f| (category(f), name(f), f.subject_key()))
        .collect();
    assert!(
        keys.windows(2).all(|pair| pair[0] < pair[1]),
        "findings are strictly ordered by (category, name, path): {keys:#?}"
    );
    assert_eq!(
        keys.len(),
        8,
        "two files x (three cites + one reasonless marker); got {keys:#?}"
    );
    assert!(
        first.iter().all(|f| f.severity() == Severity::Medium),
        "every PLINECITE finding is Medium"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Widened scope — crates/*/src .rs comments
// ─────────────────────────────────────────────────────────────────────────────

#[test]
fn crate_src_rust_files_are_in_scope_at_any_depth() {
    let in_scope = [
        "crates/reify-eval/src/a.rs",
        "crates/reify-eval/src/deep/b.rs",
        STDLIB,
    ];
    let mut files: Vec<(&str, &str)> = in_scope.iter().map(|p| (*p, CITING)).collect();
    let doc_comment = "//! Entry point.\n\n/// Mirrors cache.rs:617 exactly.\nfn main() {}\n";
    files.push(("crates/reify-cli/src/main.rs", doc_comment));
    let mut tracked = in_scope.to_vec();
    tracked.push("crates/reify-cli/src/main.rs");

    let findings = check_fixture(&files, &tracked);
    let cited: BTreeSet<&str> = findings
        .iter()
        .filter(|f| category(f) == "line-cite")
        .map(|f| f.subject_key())
        .collect();
    assert_eq!(
        cited,
        tracked.iter().copied().collect(),
        "each in-scope file yields its comment cite; got {findings:#?}"
    );
    assert_eq!(findings.len(), tracked.len(), "{findings:#?}");
}

#[test]
fn other_trees_stay_out_of_the_widened_scope() {
    let out_of_scope = [
        "crates/reify-audit/src/c.rs",
        "crates/reify-eval/tests/d.rs",
        "crates/reify-eval/benches/e.rs",
        "crates/reify-eval/build.rs",
        "crates/reify-eval/src/g.ri",
        "gui/src-tauri/src/f.rs",
        "docs/prds/p.md",
    ];
    let clean_src = "crates/reify-eval/src/clean.rs";
    let mut files: Vec<(&str, &str)> = out_of_scope.iter().map(|p| (*p, CITING)).collect();
    files.push((clean_src, CLEAN));
    let mut tracked = out_of_scope.to_vec();
    tracked.push(clean_src);

    let findings = check_fixture(&files, &tracked);
    assert!(
        findings.is_empty(),
        "the self crate, tests, benches, build scripts, .ri under src, gui and \
         docs are never scanned; got {findings:#?}"
    );
}

#[test]
fn a_tree_whose_only_source_is_the_excluded_crate_is_scope_empty() {
    let audit_src = "crates/reify-audit/src/c.rs";
    let findings = check_fixture(&[(audit_src, CITING)], &[audit_src]);
    assert_eq!(
        findings.iter().map(category).collect::<Vec<_>>(),
        vec!["scope-empty"],
        "the self-crate exclusion removes files from scope, not just findings; \
         got {findings:#?}"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Ledger settlement — check() reports only what the committed ledger lacks
// ─────────────────────────────────────────────────────────────────────────────

/// A ledger file holding `rows`, each `<path> :: <cite>`.
fn ledger(rows: &[&str]) -> String {
    let mut out = String::from("# PLINECITE baseline (fixture)\n#\n");
    for row in rows {
        out.push_str(&format!("{row}\n"));
    }
    out
}

fn ledger_row(path: &str, cite: &str) -> String {
    format!("{path} :: {cite}")
}

#[test]
fn a_ledgered_cite_is_absorbed() {
    let rows = ledger(&[&ledger_row(STDLIB, "cache.rs:617")]);
    let findings = check_fixture(&[(STDLIB, CITING), (LEDGER, &rows)], &[STDLIB, LEDGER]);
    assert!(findings.is_empty(), "got {findings:#?}");
}

#[test]
fn a_cite_the_ledger_lacks_is_new_debt() {
    let rows = ledger(&[&ledger_row(OTHER_STDLIB, "a.rs:1")]);
    let findings = check_fixture(
        &[
            (STDLIB, CITING),
            (OTHER_STDLIB, "// see a.rs:1\n"),
            (LEDGER, &rows),
        ],
        &[STDLIB, OTHER_STDLIB, LEDGER],
    );
    assert_eq!(names_in(&findings, "line-cite"), vec!["cache.rs:617"]);
    assert_eq!(findings.len(), 1, "got {findings:#?}");
    assert_eq!(findings[0].subject_key(), STDLIB);
}

#[test]
fn a_row_matching_no_live_cite_is_one_medium_stale_baseline_entry() {
    let stale = ledger_row(STDLIB, "gone.rs:1");
    let rows = ledger(&[&ledger_row(STDLIB, "cache.rs:617"), &stale]);
    let findings = check_fixture(&[(STDLIB, CITING), (LEDGER, &rows)], &[STDLIB, LEDGER]);
    assert_eq!(findings.len(), 1, "got {findings:#?}");
    let f = &findings[0];
    assert_eq!(category(f), "stale-baseline-entry");
    assert_eq!(name(f), stale, "named by the row text to delete");
    assert_eq!(f.pattern(), Pattern::PLineCite);
    assert_eq!(f.severity(), Severity::Medium);
    assert_eq!(f.subject_key(), LEDGER);
    assert_eq!(
        f.evidence(),
        vec![EvidenceRef::File {
            path: LEDGER.to_string()
        }]
    );
    assert!(
        f.summary().contains("plinecite-baseline-gen"),
        "the summary names the regeneration remedy: {}",
        f.summary()
    );
}

#[test]
fn an_untracked_ledger_is_inert() {
    let rows = ledger(&[&ledger_row(STDLIB, "gone.rs:1")]);
    let findings = check_fixture(&[(STDLIB, CITING), (LEDGER, &rows)], &[STDLIB]);
    assert_eq!(
        findings.iter().map(category).collect::<Vec<_>>(),
        vec!["line-cite"],
        "the cite is reported and the untracked row is never read; got {findings:#?}"
    );
}

#[test]
fn a_ledgered_cite_stays_absorbed_when_its_comment_moves() {
    let rows = ledger(&[&ledger_row(STDLIB, "cache.rs:617")]);
    let moved = "structure S {}\n\n\n\n\nstructure T {}\n// see cache.rs:617-621 for the rule\n";
    let findings = check_fixture(&[(STDLIB, moved), (LEDGER, &rows)], &[STDLIB, LEDGER]);
    assert!(
        findings.is_empty(),
        "the citing line's own number is not part of the row; got {findings:#?}"
    );
}

#[test]
fn re_numbering_a_ledgered_cite_is_new_debt_plus_a_stale_row() {
    let rows = ledger(&[&ledger_row(STDLIB, "cache.rs:348")]);
    let findings = check_fixture(
        &[(STDLIB, "// see cache.rs:352\n"), (LEDGER, &rows)],
        &[STDLIB, LEDGER],
    );
    assert_eq!(names_in(&findings, "line-cite"), vec!["cache.rs:352"]);
    assert_eq!(
        names_in(&findings, "stale-baseline-entry"),
        vec![ledger_row(STDLIB, "cache.rs:348")],
        "re-pointing a number is not the fix; got {findings:#?}"
    );
    assert_eq!(findings.len(), 2, "got {findings:#?}");
}

#[test]
fn allowing_a_ledgered_cite_makes_its_row_stale() {
    let rows = ledger(&[&ledger_row(STDLIB, "cache.rs:617")]);
    let allowed = "// see cache.rs:617 plinecite:allow — dated evidence\n";
    let findings = check_fixture(&[(STDLIB, allowed), (LEDGER, &rows)], &[STDLIB, LEDGER]);
    assert_eq!(
        names_in(&findings, "stale-baseline-entry"),
        vec![ledger_row(STDLIB, "cache.rs:617")],
        "an allowed cite is not debt; got {findings:#?}"
    );
    assert_eq!(findings.len(), 1, "got {findings:#?}");
}

#[test]
fn baseline_ledger_is_the_same_derivation_check_reports() {
    let dir = tempfile::tempdir().expect("tempdir");
    let files = [
        (
            STDLIB,
            "// see z.rs:9\n// see a.rs:1 plinecite:allow\n// x.ri:5\n",
        ),
        (OTHER_STDLIB, CITING),
    ];
    for (path, content) in files {
        write_file(dir.path(), path, content);
    }
    let harness = Harness::new(&[STDLIB, OTHER_STDLIB]);
    let ctx = harness.ctx(dir.path());

    let reported: BTreeSet<CiteRow> = reify_audit::plinecite::check(&ctx, &harness.tracked)
        .iter()
        .filter(|f| category(f) == "line-cite")
        .map(|f| CiteRow {
            path: f.subject_key().to_string(),
            cite: name(f).to_string(),
        })
        .collect();
    let ledger: Ledger<CiteRow> = reify_audit::plinecite::baseline_ledger(&ctx, &harness.tracked)
        .unwrap_or_else(|e| panic!("the fixture tree has an in-scope file: {e}"));
    assert_eq!(
        ledger.live, reported,
        "live debt is EXACTLY what check() reports against an empty ledger"
    );
    assert!(ledger.committed.is_empty(), "no ledger is tracked");
    assert_eq!(reported.len(), 4, "{reported:#?}");
}

/// The dispatcher enumerates once and hands the listing over: PLINECITE must
/// scan THAT listing, never re-ask `ctx.git()`. The context's git fails
/// `ls_files` outright, so a detector that re-enumerated would lose the cite.
#[test]
fn plinecite_reads_the_enumeration_it_is_handed() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_file(dir.path(), STDLIB, CITING);
    let mut harness = Harness::new(&[STDLIB]);
    harness.git.fail(GitMethod::LsFiles);

    let findings = reify_audit::plinecite::check(&harness.ctx(dir.path()), &harness.tracked);

    assert_eq!(
        findings.iter().map(category).collect::<Vec<_>>(),
        vec!["line-cite"],
        "the handed listing's cite must be reported; got {findings:#?}"
    );
    assert_eq!(findings[0].subject_key(), STDLIB);
    assert_eq!(
        harness.git.ls_files_calls(),
        0,
        "the detector must not enumerate the tree itself"
    );
}

#[test]
fn baseline_ledger_refuses_a_tree_with_nothing_in_scope() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_file(dir.path(), "docs/notes/n.md", CITING);
    let harness = Harness::new(&["docs/notes/n.md"]);
    assert!(
        reify_audit::plinecite::baseline_ledger(&harness.ctx(dir.path()), &harness.tracked)
            .is_err(),
        "an empty scope must never derive a ledger that would wipe the committed one"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Spelled lead-ins — `entity.rs ~2145`, `entity.rs (~2145`, `lib.rs line 444`
// ─────────────────────────────────────────────────────────────────────────────

const COMPILER_SRC: &str = "crates/reify-compiler/src/connect.rs";

#[test]
fn a_spelled_line_cite_is_reported_verbatim() {
    let content = "fn f() {}\n// guard at entity.rs (~2145) and (lib.rs line 444)\n";
    let findings = check_fixture(&[(COMPILER_SRC, content)], &[COMPILER_SRC]);
    let cites = ["entity.rs (~2145", "lib.rs line 444"];
    assert_eq!(names_in(&findings, "line-cite"), cites, "got {findings:#?}");
    assert_eq!(findings.len(), cites.len(), "got {findings:#?}");
    for (f, cite) in findings.iter().zip(cites) {
        assert_eq!(f.subject_key(), COMPILER_SRC);
        assert_eq!(f.evidence(), vec![file_line(COMPILER_SRC, 2, Some(cite))]);
    }
}

#[test]
fn a_spelled_cite_is_absorbed_by_its_verbatim_row() {
    let rows = ledger(&[&ledger_row(COMPILER_SRC, "entity.rs (~2145")]);
    let findings = check_fixture(
        &[
            (COMPILER_SRC, "// guard at entity.rs (~2145)\n"),
            (LEDGER, &rows),
        ],
        &[COMPILER_SRC, LEDGER],
    );
    assert!(
        findings.is_empty(),
        "a row holding a space and a paren round-trips; got {findings:#?}"
    );
}

#[test]
fn re_spelling_a_ledgered_cite_is_new_debt_plus_a_stale_row() {
    let rows = ledger(&[&ledger_row(COMPILER_SRC, "entity.rs ~2145")]);
    let findings = check_fixture(
        &[(COMPILER_SRC, "// see entity.rs:2145\n"), (LEDGER, &rows)],
        &[COMPILER_SRC, LEDGER],
    );
    assert_eq!(names_in(&findings, "line-cite"), vec!["entity.rs:2145"]);
    assert_eq!(
        names_in(&findings, "stale-baseline-entry"),
        vec![ledger_row(COMPILER_SRC, "entity.rs ~2145")],
        "re-spelling a number is not the fix; got {findings:#?}"
    );
    assert_eq!(findings.len(), 2, "got {findings:#?}");
}

// ─────────────────────────────────────────────────────────────────────────────
// CLI — reachable by `--pattern PLINECITE`, and exit-neutral
// ─────────────────────────────────────────────────────────────────────────────

fn git_in(root: &Path, args: &[&str]) {
    let out = reify_git_env::command(root)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("git {args:?} failed to spawn: {e}"));
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn pattern_plinecite_reports_a_line_cite_and_exits_zero() {
    if Command::new("git").arg("--version").output().is_err() {
        eprintln!("plinecite: skipping the CLI test — git not available");
        return;
    }
    let repo = tempfile::tempdir().expect("repo tempdir");
    let aux = tempfile::tempdir().expect("aux tempdir");
    git_in(repo.path(), &["init", "-q"]);
    write_file(repo.path(), STDLIB, CITING);
    git_in(repo.path(), &["add", "-A"]);

    let tasks_file = aux.path().join("tasks.json");
    std::fs::write(&tasks_file, "[]").expect("write tasks.json");
    let runs_db = aux.path().join("runs.db");
    Connection::open(&runs_db)
        .expect("open runs.db")
        .execute_batch("CREATE TABLE events (task_id TEXT, event_type TEXT);")
        .expect("create events table");

    let mut cmd = Command::new(reify_test_support::test_package::bin_exe("reify-audit"));
    cmd.args([
        "--pattern",
        "PLINECITE",
        "--no-jcodemunch",
        "--project-root",
    ])
    .arg(repo.path())
    .arg("--tasks-file")
    .arg(&tasks_file)
    .arg("--runs-db")
    .arg(&runs_db);
    reify_git_env::sanitize(&mut cmd);
    let out = cmd
        .output()
        .expect("invoke reify-audit --pattern PLINECITE");
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert_eq!(
        out.status.code(),
        Some(0),
        "PLINECITE is Medium-only, so it never moves the exit code; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("\"PLineCite\""),
        "the dispatch arm must route to the PLINECITE lane; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("line-cite: cache.rs:617"),
        "the seeded cite must be reported; stderr:\n{stderr}"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Real tree
// ─────────────────────────────────────────────────────────────────────────────

/// `check()` over the real tree: every finding is well-formed and the output
/// is deterministic. No count is pinned.
///
/// Determinism is proved from ONE run: strictly increasing
/// `(category, name, path)` keys make the order total, so it cannot depend on
/// hash iteration. Two-run equality is pinned hermetically.
#[test]
fn real_repo_plinecite_smoke() {
    let root = repo_root();
    let git = RealGitOps::new(root.clone());
    let conn = Connection::open_in_memory().expect("in-memory sqlite");
    let jc = MockJCodemunchOps::new();
    let tracked = git
        .ls_files()
        .unwrap_or_else(|e| panic!("the smoke needs a tree git can list: {e}"));
    let ctx = AuditContext::new(root, &conn, &git, &jc);
    let findings = reify_audit::plinecite::check(&ctx, &tracked);
    let keys: Vec<(&str, &str, &str)> = findings
        .iter()
        .map(|f| (category(f), name(f), f.subject_key()))
        .collect();
    assert!(
        keys.windows(2).all(|pair| pair[0] < pair[1]),
        "findings must be strictly ordered by (category, name, path): {keys:#?}"
    );

    for f in &findings {
        assert_eq!(f.pattern(), Pattern::PLineCite, "{f:#?}");
        assert_eq!(f.severity(), Severity::Medium, "{f:#?}");
        match category(f) {
            "line-cite" | "allow-missing-reason" => assert_line_finding_well_formed(f),
            "stale-baseline-entry" | "scope-empty" => assert_ledger_finding_well_formed(f),
            other => panic!("unknown category {other:?}: {f:#?}"),
        }
    }
}

/// A finding about one citing line: its evidence is that in-scope line.
fn assert_line_finding_well_formed(f: &Finding) {
    let [EvidenceRef::FileLine { path, line, symbol }] = f.evidence() else {
        panic!("exactly one FileLine evidence expected: {f:#?}");
    };
    assert!(
        reify_audit::plinecite::in_scope(path) && *line >= 1,
        "evidence must be an in-scope line: {f:#?}"
    );
    assert_eq!(f.subject_key(), *path, "{f:#?}");
    let handle = symbol.clone().unwrap_or_else(|| format!("{path}:{line}"));
    assert_eq!(
        name(f),
        handle,
        "the summary names the handle the evidence carries: {f:#?}"
    );
    assert_eq!(
        symbol.is_some(),
        category(f) == "line-cite",
        "only a line cite names a cite: {f:#?}"
    );
}

/// A finding about the ledger file as a whole: its evidence is the ledger.
fn assert_ledger_finding_well_formed(f: &Finding) {
    assert_eq!(f.subject_key(), LEDGER, "{f:#?}");
    assert_eq!(
        f.evidence(),
        vec![EvidenceRef::File {
            path: LEDGER.to_string()
        }],
        "{f:#?}"
    );
}

/// The committed ledger is tracked (an untracked one is inert), carries the
/// generated preamble, is in the exact form the generator renders, and lists
/// only in-scope paths with a cite each — properties of the committed file
/// alone. Whether its rows still match live cites is NOT pinned: that reads
/// every crate's comments, so it would red this crate's tests on any
/// de-numbering elsewhere (the time-bomb rule `baseline_report_freshness.rs`
/// records).
#[test]
fn committed_ledger_is_tracked_and_in_generated_form() {
    let root = repo_root();
    assert!(
        RealGitOps::new(root.clone())
            .ls_files()
            .is_ok_and(|tracked| tracked.contains(LEDGER)),
        "{LEDGER} must be git-tracked — an untracked ledger is inert"
    );
    let content = std::fs::read_to_string(root.join(LEDGER))
        .unwrap_or_else(|e| panic!("{LEDGER} must be readable: {e}"));
    assert!(
        content.starts_with(BASELINE_HEADER),
        "{LEDGER} must start with BASELINE_HEADER; regenerate it rather than hand-editing"
    );
    let rows = parse_baseline(&content);
    assert_eq!(
        render_baseline(&rows),
        content,
        "{LEDGER} must be in generated form (sorted, one row per line)"
    );
    for row in &rows {
        assert!(
            reify_audit::plinecite::in_scope(&row.path) && !row.cite.is_empty(),
            "every row is an in-scope path and a cite: {row:?}"
        );
    }
}
