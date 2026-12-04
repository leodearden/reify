//! `pdoccover-baseline-gen` — the regenerator of
//! `crates/reify-audit/pdoccover-baseline.txt` — driven as a real binary over
//! hermetic, staged git repos.
//!
//! The binary owns only its flags and the choice between `Ledger::kept()` and
//! the full live debt; the row derivation is `pdoccover::baseline_ledger` and
//! the bytes are `pdoccover_baseline::render_baseline`. What is pinned here is
//! what the binary alone can break: stdout purity, the exit-code contract, and
//! that growth needs `--admit-new`.

use reify_audit::pdoccover_baseline::{
    BASELINE_HEADER, BASELINE_PATH, BaselineRow, parse_baseline, render_baseline,
};
use reify_audit::{AuditContext, Finding, GitOps, MockJCodemunchOps, RealGitOps, TrackedFiles};
use reify_test_support::test_package;
use rusqlite::Connection;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "common/remedy_command.rs"]
mod remedy_command;

/// `git` on PATH. `false` means "skipped", with the reason already on stderr.
fn git_available(check: &str) -> bool {
    if Command::new("git").arg("--version").output().is_err() {
        eprintln!("pdoccover_baseline: skipping {check} — git not available");
        return false;
    }
    true
}

/// Run `git` in `root`, panicking on failure. Built through
/// `reify_git_env` so an ambient `GIT_INDEX_FILE` (exported by
/// `hooks/pre-commit`) cannot redirect staging into the parent repository.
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

fn write_file(root: &Path, rel: &str, content: &str) {
    let full = root.join(rel);
    std::fs::create_dir_all(full.parent().expect("fixture path has a parent"))
        .expect("create_dir_all");
    std::fs::write(&full, content).expect("write fixture file");
}

/// A hermetic git repo with `files` written and STAGED — `RealGitOps` reads
/// the index, so no commit (and no committer identity) is needed.
fn staged_fixture(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    git_in(dir.path(), &["init", "-q"]);
    for (rel, content) in files {
        write_file(dir.path(), rel, content);
    }
    git_in(dir.path(), &["add", "-A"]);
    dir
}

/// A `RealGitOps` context over `root` and its `git ls-files` listing —
/// PDOCCOVER reads only the listing and the working tree, so the sqlite and
/// jcodemunch seams are inert.
fn with_ctx<R>(root: &Path, f: impl FnOnce(&AuditContext<'_>, &TrackedFiles) -> R) -> R {
    let git = RealGitOps::new(root.to_path_buf());
    let tracked = git
        .ls_files()
        .unwrap_or_else(|e| panic!("the fixture must be a tree git can list: {e}"));
    let conn = Connection::open_in_memory().expect("in-memory sqlite");
    let jc = MockJCodemunchOps::new();
    let ctx = AuditContext::new(root.to_path_buf(), &conn, &git, &jc);
    f(&ctx, &tracked)
}

/// The real generator aimed at `root`. Sanitized directly: the program is a
/// reify binary that runs git internally, not git itself.
fn run_generator(root: &Path, extra: &[&str]) -> Output {
    let mut cmd = Command::new(test_package::bin_exe("pdoccover-baseline-gen"));
    cmd.arg("--project-root").arg(root).args(extra);
    reify_git_env::sanitize(&mut cmd);
    cmd.output().expect("pdoccover-baseline-gen spawns")
}

const UNITS: &str = "crates/reify-compiler/src/units.rs";
const CHUNK: &str = "crates/reify-mcp/src/tools/chunks/stdlib.md";

/// A tree whose live debt and committed ledger overlap in every way:
///
/// - `kept_op` — undocumented AND ledgered → kept;
/// - `new_op` — undocumented, not ledgered → new debt;
/// - `ghost_op` — claimed by the chunk, declared nowhere → new fabrication debt;
/// - `stale_doc_op` — ledgered, but now documented → stale;
/// - `vanished_op` — ledgered, declared by no registry → stale.
fn ledger_fixture() -> tempfile::TempDir {
    staged_fixture(&[
        (
            UNITS,
            "pub const GEOMETRY_FUNCTION_NAMES: &[&str] = &[\n    \"kept_op\",\n    \
             \"new_op\",\n    \"stale_doc_op\",\n];\n",
        ),
        (
            CHUNK,
            "# Stdlib\n\n- `stale_doc_op(x)` — now documented.\n\
             - `ghost_op(x)` — ahead of the implementation.\n",
        ),
        (BASELINE_PATH, "kept_op\nstale_doc_op\nvanished_op\n"),
    ])
}

fn undocumented(name: &str) -> BaselineRow {
    BaselineRow::Undocumented(name.to_string())
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("the ledger is UTF-8")
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A listing holding neither a registry nor a chunk must exit 3 with NOTHING
/// on stdout: the documented `… > pdoccover-baseline.txt` recipe has already
/// truncated the ledger, and even a header-only render IS the wipe.
#[test]
fn the_generator_refuses_a_degenerate_census() {
    if !git_available("the_generator_refuses_a_degenerate_census") {
        return;
    }
    let dir = staged_fixture(&[("README.md", "# not a PDOCCOVER input\n")]);

    let out = run_generator(dir.path(), &[]);

    assert_eq!(out.status.code(), Some(3), "stderr:\n{}", stderr_of(&out));
    assert!(out.stdout.is_empty(), "got:\n{}", stdout_of(&out));
    assert!(
        stderr_of(&out).contains(BASELINE_PATH),
        "the refusal must name the ledger it declined to overwrite; got:\n{}",
        stderr_of(&out)
    );
}

/// A root git cannot enumerate exits 3 with NOTHING on stdout, and says so:
/// the failure is the enumeration, not an empty census.
#[test]
fn the_generator_refuses_a_root_git_cannot_enumerate() {
    if !git_available("the_generator_refuses_a_root_git_cannot_enumerate") {
        return;
    }
    let not_a_repo = tempfile::tempdir().expect("tempdir");
    write_file(
        not_a_repo.path(),
        UNITS,
        "pub const GEOMETRY_FUNCTION_NAMES: &[&str] = &[\n    \"kept_op\",\n];\n",
    );
    write_file(not_a_repo.path(), CHUNK, "# Stdlib\n");

    let out = run_generator(not_a_repo.path(), &[]);
    let stderr = stderr_of(&out);

    assert_eq!(out.status.code(), Some(3), "stderr:\n{stderr}");
    assert!(out.stdout.is_empty(), "got:\n{}", stdout_of(&out));
    assert!(
        stderr.contains("cannot enumerate the tree") && stderr.contains("ls-files"),
        "stderr must name the enumeration failure; got:\n{stderr}"
    );
    assert!(
        !stderr.contains("registry census") && !stderr.contains("no tracked chunk"),
        "a tree git could not list is not a degenerate census; got:\n{stderr}"
    );
}

/// Help renders no ledger, so it must not report success: under the
/// documented redirect a zero-byte ledger with exit 0 reads as "no debt".
#[test]
fn the_generator_refuses_to_report_success_for_help() {
    if !git_available("the_generator_refuses_to_report_success_for_help") {
        return;
    }
    let dir = ledger_fixture();

    for flag in ["--help", "-h"] {
        let out = run_generator(dir.path(), &[flag]);

        assert_eq!(out.status.code(), Some(2), "{flag}: {}", stderr_of(&out));
        assert!(out.stdout.is_empty(), "{flag}: got:\n{}", stdout_of(&out));
        assert!(
            stderr_of(&out).contains("Usage:"),
            "{flag} must still print its usage, on stderr"
        );
    }
}

/// Only `--project-root` names the root: a stray positional — say a
/// mistyped flag value — is refused like an unknown flag, never silently taken
/// as a different tree to regenerate from.
#[test]
fn the_generator_rejects_an_unknown_argument() {
    if !git_available("the_generator_rejects_an_unknown_argument") {
        return;
    }
    let dir = ledger_fixture();

    for arg in ["--rebless", "elsewhere"] {
        let out = run_generator(dir.path(), &[arg]);

        assert_eq!(out.status.code(), Some(2), "{arg}: {}", stderr_of(&out));
        assert!(out.stdout.is_empty(), "{arg}: got:\n{}", stdout_of(&out));
    }
}

/// The default regeneration writes `Ledger::kept()`: stale rows go, and new
/// debt — omission or fabrication — is NOT admitted, only counted on stderr.
#[test]
fn the_default_regeneration_only_shrinks() {
    if !git_available("the_default_regeneration_only_shrinks") {
        return;
    }
    let dir = ledger_fixture();

    let out = run_generator(dir.path(), &[]);

    assert_eq!(out.status.code(), Some(0), "stderr:\n{}", stderr_of(&out));
    assert_eq!(
        stdout_of(&out),
        render_baseline(&[undocumented("kept_op")].into()),
        "stdout must be exactly the kept rows"
    );
    let stderr = stderr_of(&out);
    assert!(
        stderr.contains("2 new-debt row(s) NOT admitted") && stderr.contains("--admit-new"),
        "stderr must count the un-admitted debt and name the flag that admits it; \
         got:\n{stderr}"
    );
}

/// `--admit-new` ledgers ALL live debt, and the file it writes is exactly one
/// the ratchet accepts — generation and enforcement are one derivation (PRD
/// §6.6).
#[test]
fn admit_new_ledgers_all_live_debt_and_the_ratchet_accepts_it() {
    if !git_available("admit_new_ledgers_all_live_debt_and_the_ratchet_accepts_it") {
        return;
    }
    let dir = ledger_fixture();
    let root = dir.path();

    let out = run_generator(root, &["--admit-new"]);

    assert_eq!(out.status.code(), Some(0), "stderr:\n{}", stderr_of(&out));
    let expected: BTreeSet<BaselineRow> = [
        undocumented("kept_op"),
        undocumented("new_op"),
        BaselineRow::Fabricated {
            chunk: CHUNK.to_string(),
            name: "ghost_op".to_string(),
        },
    ]
    .into();
    let ledger = stdout_of(&out);
    assert_eq!(ledger, render_baseline(&expected));

    write_file(root, BASELINE_PATH, &ledger);
    git_in(root, &["add", "-A"]);
    let findings = with_ctx(root, reify_audit::pdoccover::check);
    assert!(
        findings.is_empty(),
        "a freshly admitted ledger must satisfy its own ratchet; got {findings:?}"
    );
}

fn stale_entries(root: &Path) -> Vec<Finding> {
    with_ctx(root, reify_audit::pdoccover::check)
        .into_iter()
        .filter(|f| f.kind().token() == "stale-baseline-entry")
        .collect()
}

/// The stale-baseline-entry remedy, typed exactly as the findings quote it
/// from the repo root, must rewrite the ledger to the kept rows in place.
#[test]
fn the_stale_entry_remedy_run_verbatim_clears_the_stale_rows() {
    if !git_available("the_stale_entry_remedy_run_verbatim_clears_the_stale_rows") {
        return;
    }
    let dir = ledger_fixture();
    let stale = stale_entries(dir.path());
    assert_eq!(
        stale.len(),
        2,
        "the fixture holds two stale rows; got {stale:#?}"
    );
    let commands: BTreeSet<&str> = stale
        .iter()
        .map(|f| remedy_command::quoted_cargo_run(f.detail()))
        .collect();
    let [command] = commands.into_iter().collect::<Vec<_>>()[..] else {
        panic!("every stale-baseline-entry must quote the same remedy; got {stale:#?}");
    };

    let out = remedy_command::run_cargo_run(command, dir.path());

    assert_eq!(out.status.code(), Some(0), "stderr:\n{}", stderr_of(&out));
    let written =
        std::fs::read_to_string(dir.path().join(BASELINE_PATH)).expect("the ledger is readable");
    assert_eq!(
        written,
        render_baseline(&[undocumented("kept_op")].into()),
        "the remedy `{command}` must rewrite the ledger in place"
    );
    let still_stale = stale_entries(dir.path());
    assert!(
        still_stale.is_empty(),
        "after `{command}` no row may be stale; got {still_stale:#?}"
    );
}

// -----------------------------------------------------------------------
// The committed ledger
// -----------------------------------------------------------------------

/// The repo root, when this run is inside a git checkout with `git` on PATH;
/// `None` means skipped, with the reason on stderr.
fn live_checkout(check: &str) -> Option<PathBuf> {
    if !git_available(check) {
        return None;
    }
    let root = reify_test_support::workspace_root::workspace_root()
        .canonicalize()
        .expect("canonicalize repo root");
    if !root.join(".git").exists() {
        eprintln!("pdoccover_baseline: skipping {check} — {root:?} is not a git checkout");
        return None;
    }
    Some(root)
}

fn committed_ledger(root: &Path) -> String {
    std::fs::read_to_string(root.join(BASELINE_PATH))
        .unwrap_or_else(|e| panic!("{BASELINE_PATH} must exist: {e}"))
}

/// The ledger is tracked (PDOCCOVER ignores an untracked one), carries the
/// generated preamble, and is in the exact form the generator renders — a
/// property of the committed file alone. Whether its rows still match live
/// debt reads chunks and `units.rs` this crate does not own, so that is the
/// hard gate's ratchet (`tests/infra/test_reify_audit_pdoccover.sh`), not a
/// cargo test here.
#[test]
fn the_committed_baseline_is_tracked_and_carries_the_generated_header() {
    let Some(root) =
        live_checkout("the_committed_baseline_is_tracked_and_carries_the_generated_header")
    else {
        return;
    };
    let content = committed_ledger(&root);

    let tracked = reify_git_env::command(&root)
        .args(["ls-files", "--error-unmatch", BASELINE_PATH])
        .output()
        .expect("git ls-files spawns");
    assert!(
        tracked.status.success(),
        "{BASELINE_PATH} must be git-tracked — an untracked ledger is inert"
    );
    assert!(
        content.starts_with(BASELINE_HEADER),
        "{BASELINE_PATH} must start with BASELINE_HEADER; regenerate it rather than \
         hand-editing"
    );
    assert_eq!(
        render_baseline(&parse_baseline(&content)),
        content,
        "{BASELINE_PATH} must be in generated form (sorted, one row per line)"
    );
}
