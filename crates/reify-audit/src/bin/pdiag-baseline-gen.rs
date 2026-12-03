//! `pdiag-baseline-gen` — the SINGLE canonical regenerator for
//! `crates/reify-audit/pdiag-baseline.txt` (task #5405, PRD §6.6/§7).
//!
//! It is a thin renderer over `pdiag::census_summary` (`pdiag::live_counts`
//! plus the swept-file total) — the exact census `pdiag::check` diffs against
//! this manifest. Using ONE Rust derivation for
//! both generation and enforcement is what makes drift structurally
//! impossible: a freshly regenerated baseline is, by construction, one the
//! ratchet accepts. (The same reason `ptodo-baseline-gen` calls
//! `Finding::fingerprint` rather than re-deriving fingerprints, and the reason
//! neither has a `sed`/`awk` recipe.)
//!
//! Usage:
//! ```text
//! cargo run -p reify-audit --bin pdiag-baseline-gen -- --project-root . \
//!   > crates/reify-audit/pdiag-baseline.txt
//! ```
//!
//! Output: a `#` header block, then one `<path> <count>` row per swept file
//! carrying at least one code-less `Diagnostic::error(...)` /
//! `Diagnostic::warning(...)` site, ascending by path (`BTreeMap` order — the
//! order `parse_baseline` requires). Files with zero code-less sites get NO row
//! — a `0` row is a parse error, since a clean file's absence is the only
//! spelling of "clean". Diagnostics go to stderr; stdout is the manifest and
//! nothing else.
//!
//! Exit codes: `0` on a census that reached at least one swept file — this tool
//! reports the tree, it does not judge it, so a big backlog still exits 0
//! (judging is `reify-audit --pattern PDIAG`'s job). `2` on a bad argument, and
//! on `-h`/`--help`, which produces no census either: exit 0 is reserved for a
//! run that actually rendered a manifest, so no invocation can leave the
//! redirect target truncated AND report success.
//! `3` when nothing can be rendered, and before anything reaches stdout, so
//! the recipe above cannot truncate the ratchet's own manifest to a
//! header-only file. Two cases: `git ls-files` cannot enumerate the tree (not
//! a git work-tree, a mistyped `--project-root`, a git failure, or nothing
//! tracked), or the census reached zero swept files. The symmetric guards on
//! the enforcement side are the dispatcher's run-level `unexamined` High and
//! `pdiag::check`'s `pdiag-census-empty` High; both halves of the ratchet fail
//! loud when their census vanishes.
//!
//! **Regenerating is not a remediation.** Rerunning this after adding a
//! code-less diagnostic simply re-blesses it. The remediation triad — attach a
//! `DiagnosticCode`, take the reviewed `// pdiag:allow — reason` opt-out, or
//! shrink the row by fixing sites — is in
//! `docs/notes/diagnostic-severity-policy.md` §3. The one High finding that IS
//! answered by rerunning this is a pure move or rename, whose sites all predate
//! the move and so have nothing to edit (§3(d) there).

use std::path::PathBuf;

// `NoopJCodemunchOps` is the library's: PDIAG is a purely structural lane
// (the tree's listing plus working-tree reads) and never touches the
// jcodemunch seam, but `AuditContext` requires the field.
use reify_audit::{AuditContext, GitOps, NoopJCodemunchOps, RealGitOps};

fn main() {
    // Minimal arg parse: `--project-root <path>` (default "."). A bare first
    // positional argument is also accepted as the project root for convenience.
    let mut project_root = ".".to_string();
    let mut argv = std::env::args().skip(1);
    while let Some(arg) = argv.next() {
        match arg.as_str() {
            "--project-root" => {
                project_root = argv.next().unwrap_or_else(|| {
                    eprintln!("pdiag-baseline-gen: --project-root requires a value");
                    std::process::exit(2);
                });
            }
            "-h" | "--help" => {
                eprintln!(
                    "Usage: pdiag-baseline-gen [--project-root <path>]\n\
                     Emits the PDIAG per-file code-less-site manifest to stdout,\n\
                     ascending by path. Redirect into \
                     crates/reify-audit/pdiag-baseline.txt.\n\
                     Policy + remediation: docs/notes/diagnostic-severity-policy.md"
                );
                // Exit 2, NOT 0. Help produces no census, and under the
                // documented recipe the shell has already truncated the
                // redirect target before this process started — so a
                // successful exit with empty stdout leaves a ZERO-BYTE
                // manifest and reports success. That is strictly worse than
                // the `swept == 0` case exit 3 guards: `parse_baseline("")`
                // SUCCEEDS, so the ratchet would then read an empty baseline
                // and flag every code-less file as a `NewFile` High. Every
                // path that reaches the end of this process without a census
                // exits non-zero, so the invariant is uniform rather than
                // per-flag.
                std::process::exit(2);
            }
            other if !other.starts_with('-') => project_root = other.to_string(),
            other => {
                eprintln!("pdiag-baseline-gen: unknown argument {other:?}");
                std::process::exit(2);
            }
        }
    }

    let root = PathBuf::from(&project_root);
    let git = RealGitOps::new(root.clone());
    // Enumerated BEFORE anything reaches stdout, for the same truncation reason
    // as the `swept == 0` refusal below.
    let tracked = git.ls_files().unwrap_or_else(|e| {
        eprintln!(
            "pdiag-baseline-gen: cannot enumerate the tree: {e} — refusing to emit a \
             manifest that would truncate crates/reify-audit/pdiag-baseline.txt; run inside \
             a git work-tree (--project-root {project_root:?}) whose `git ls-files` lists the \
             tree"
        );
        std::process::exit(3);
    });
    // `conn`/`task_metadata` are inert placeholders the PDIAG lane never reads.
    let conn = rusqlite::Connection::open_in_memory()
        .expect("in-memory sqlite connection for AuditContext placeholder");
    let jc = NoopJCodemunchOps;
    let ctx = AuditContext::new(root, &conn, &git, &jc);

    // `census_summary` is `live_counts` plus the swept-file count: the counts
    // already omit zero-count files and yield ascending path order, which is
    // exactly the manifest's grammar — hence "thin renderer" — while `swept`
    // is what distinguishes a clean tree from a census that never happened.
    let (swept, counts) = reify_audit::pdiag::census_summary(&ctx, &tracked);

    // The generator's half of the fail-loud-on-a-vanished-census posture.
    // Checked BEFORE anything reaches stdout: the documented recipe redirects
    // stdout over the committed manifest, and the shell truncates that file
    // before this process even starts, so "print a header and exit 0" IS the
    // wipe. `swept == 0` is the only degenerate case — an empty `counts` with a
    // real sweep is a clean tree, and a clean tree's zero-row manifest is the
    // end state the ratchet is aimed at.
    if swept == 0 {
        eprintln!(
            "pdiag-baseline-gen: the tracked tree holds no swept file — refusing to emit a \
             manifest that would truncate crates/reify-audit/pdiag-baseline.txt to its \
             header. Check that --project-root ({project_root:?}) points at the reify \
             worktree and that the swept scope still matches it."
        );
        std::process::exit(3);
    }

    // Both halves — the census AND the `#` preamble plus row rendering — are
    // the library's, so this binary owns no derivation of the manifest format
    // at all. `pdiag::BASELINE_HEADER` and `pdiag::render_baseline` are what
    // `tests/pdiag_baseline.rs` asserts on; while they lived here they were
    // unreachable from any test, and the generator's real bytes went
    // unpinned.

    print!("{}", reify_audit::pdiag::render_baseline(&counts));

    let sites: u32 = counts.values().sum();
    eprintln!(
        "pdiag-baseline-gen: {swept} swept file(s), {} with rows, {sites} code-less site(s)",
        counts.len()
    );
}
