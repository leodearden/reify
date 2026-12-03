//! The git seam: the [`GitOps`] trait every detector reads git through, its production [`RealGitOps`] impl, and the test-support `MockGitOps`.

use crate::git_history::{BranchMessages, FirstParentChanges, parse_tip, tip_argv};
use serde::{Deserialize, Serialize};
#[cfg(any(test, feature = "test-support"))]
use std::collections::HashMap;
use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(test, feature = "test-support"))]
use std::sync::atomic::AtomicUsize;

/// A git commit row (subject is the first line of the commit message).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommit {
    pub sha: String,
    pub subject: String,
}

/// A git question git did not answer: the command that ran (its arguments,
/// space-joined, without the leading `git`) and why it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitError {
    pub command: String,
    pub stderr: String,
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "git {} failed: {}", self.command, self.stderr)
    }
}

impl std::error::Error for GitError {}

/// Why there is no [`TrackedFiles`] to hand a detector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnumerationError {
    /// `git ls-files` itself failed.
    Git(GitError),
    /// `git ls-files` ran and listed nothing.
    Empty,
}

impl std::fmt::Display for EnumerationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EnumerationError::Git(e) => e.fmt(f),
            EnumerationError::Empty => f.write_str("git ls-files listed no tracked file"),
        }
    }
}

impl std::error::Error for EnumerationError {}

/// The tracked files of the working tree, as `git ls-files` listed them:
/// root-relative, in listing order, and never none.
#[derive(Debug, Clone)]
pub struct TrackedFiles {
    paths: Vec<String>,
    members: HashSet<String>,
}

impl TrackedFiles {
    /// The listing `paths`, or [`EnumerationError::Empty`] when it lists
    /// nothing: an empty listing is a tree nothing can be checked against.
    pub fn new(paths: Vec<String>) -> Result<Self, EnumerationError> {
        if paths.is_empty() {
            return Err(EnumerationError::Empty);
        }
        let members = paths.iter().cloned().collect();
        Ok(TrackedFiles { paths, members })
    }

    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    pub fn contains(&self, path: &str) -> bool {
        self.members.contains(path)
    }
}

/// `git log --format=...` template used by [`RealGitOps::log_grep`] and
/// referenced from the [`GitOps::log_grep`] trait doc so a second
/// implementation (e.g. a future async / git2-based variant) follows the
/// same wire format the parser expects: SHA, tab (`%x09` = `\t`), subject.
pub const LOG_GREP_FORMAT: &str = "%H%x09%s";

/// All git operations the detectors need. Production: [`RealGitOps`] shells
/// out via [`std::process::Command`]. Tests: [`MockGitOps`] (gated behind
/// `feature = "test-support"`) holds canned answers.
///
/// Object-safe by design — `AuditContext` holds `&'a dyn GitOps` so the
/// production and mock impls coexist behind the same vtable.
pub trait GitOps {
    /// Equivalent of `git log <branch> --grep=<pattern> --format=<F>` where
    /// `F` is [`LOG_GREP_FORMAT`] (SHA, tab, subject). Returns one
    /// [`GitCommit`] per matching commit in `git log`'s default order
    /// (newest-first / reverse-chronological). The P5 detector unions all
    /// returned commits' diffs and does not depend on the order; future
    /// detectors that DO care about order must rely on this contract
    /// explicitly.
    ///
    /// `Ok(vec![])` means git ran and matched nothing; `Err` means git did not
    /// answer, which is not evidence that no commit matches.
    fn log_grep(&self, branch: &str, pattern: &str) -> Result<Vec<GitCommit>, GitError>;

    /// `git diff --name-only --no-renames <from>..<to>`. Returns the set of
    /// paths changed between the two refs. Renames are reported as
    /// delete + add (both sides), for the reason given on
    /// [`GitOps::changed_paths_in_commit`]. `Err` means git did not answer (an
    /// unknown ref, a non-repo), which is not evidence that nothing changed.
    fn diff_changed_paths(&self, from: &str, to: &str) -> Result<Vec<String>, GitError>;

    /// Returns the paths changed by commit `commit` itself, i.e.
    /// `git diff --name-only <commit>^1..<commit>`. For a standard `--no-ff`
    /// merge commit M (first parent M^1 = pre-merge main tip, result = M) this
    /// is exactly the task's net delta. Deletions are reported like any other
    /// change, and renames are reported as delete + add — the diff runs
    /// `--no-renames`, so BOTH the old and the new path appear rather than
    /// git's default of collapsing a detected rename to the destination alone.
    /// That is load-bearing: a corroboration leg must be able to see the old
    /// path, or a task declaring its pre-rename deliverable is refused for work
    /// that did land. `Err` means git did not answer — an unreachable or
    /// recycled SHA, a root commit with no `^1`, or a non-repo — which is not a
    /// commit that changed nothing.
    ///
    /// The `--name-only` sibling of [`GitOps::diff_added_lines_in_commit`], and
    /// it exists for the same reason. `diff_changed_paths(main, X)` is
    /// DEGENERATE once `X` is an ancestor of main: `main..X` is a two-point
    /// TREE diff, so the paths the two trees agree on — which, post-merge, are
    /// exactly the paths `X` introduced — are excluded by construction, and
    /// what comes back is the reverse-delta of whatever landed after `X`. A
    /// leg built on it can therefore never corroborate a landed task. Post-merge
    /// the correct question is "what did this commit change".
    fn changed_paths_in_commit(&self, commit: &str) -> Result<Vec<String>, GitError>;

    /// `git check-ignore -- <path>` — `Ok(true)` iff `path` is gitignored
    /// (or matches a negated rule that re-ignores), `Ok(false)` iff git ran
    /// and it is not. `Err` means the question is UNANSWERED, which is not
    /// evidence that the path is not ignored.
    fn is_gitignored(&self, path: &str) -> Result<bool, GitError>;

    /// [`GitOps::is_gitignored`] for each of `paths`, in order, asked as one
    /// question: `Ok` holds exactly the answer each per-path call would give.
    /// `Err` means the batch went unanswered as a whole, git refusing a whole
    /// batch for one path it rejects; whether to ask path by path instead is
    /// the caller's policy.
    fn is_gitignored_each(&self, paths: &[String]) -> Result<Vec<bool>, GitError>;

    /// `Ok(true)` iff `path` resolves on `branch` to a tracked file OR a
    /// directory containing tracked files (git does not track empty dirs),
    /// equivalent to `git ls-tree <branch> -- <path>` returning non-empty;
    /// `Ok(false)` iff git ran and it does not. `Err` (missing repo or ref, an
    /// unreadable pack) means the question is UNANSWERED, which is not
    /// evidence that the path is absent.
    fn path_tracked_on(&self, branch: &str, path: &str) -> Result<bool, GitError>;

    /// Returns the added lines in `git diff <from>..<to> -- <path>` as
    /// `(new_side_line_no, content)` pairs — one entry per `+` line in the
    /// unified diff, with the leading `+` stripped. Line numbers track the
    /// new-file side (the `+c` field of each `@@ -a,b +c,d @@` hunk header).
    /// `Ok(vec![])` means the path has no added lines; `Err` means git did not
    /// answer (e.g. the branch does not exist).
    fn diff_added_lines(
        &self,
        from: &str,
        to: &str,
        path: &str,
    ) -> Result<Vec<(usize, String)>, GitError>;

    /// Returns the added lines introduced by commit `commit` into `path`, i.e.
    /// `git diff <commit>^1..<commit> -- <path>`. For a standard `--no-ff` merge
    /// commit M (first parent M^1 = pre-merge main tip, result = M), this yields
    /// exactly the task's net delta on the given path. `Err` means git did not
    /// answer, e.g. for an unreachable or recycled commit SHA.
    ///
    /// Used by P2's reaped-branch recall path: when `done_provenance.commit` is
    /// set and reachable from `main`, the task's `task/N` branch has typically
    /// been reaped by the orchestrator — but the merge commit M survives on
    /// `main`, so `git diff M^1..M` recovers the exact task delta.
    fn diff_added_lines_in_commit(
        &self,
        commit: &str,
        path: &str,
    ) -> Result<Vec<(usize, String)>, GitError>;

    /// A superset of the `+` lines that [`GitOps::diff_added_lines_in_commit`]
    /// returns for `commit` and each `p` in `paths`, as `(line_no, content)`
    /// pairs, or `Err` when git did not answer. A caller asking "could any
    /// per-path diff add a line like this" asks once. Line numbers are not
    /// comparable with the per-path answers'. No paths ask nothing: `Ok(vec![])`.
    ///
    /// [`RealGitOps`] makes one `git diff --no-renames <commit>^1..<commit> --
    /// <paths…>`: a single-pathspec diff can pair a rename only within that
    /// pathspec, and `--no-renames` renders any such pair as a whole-file add,
    /// so every per-path `+` line is among its lines.
    fn added_lines_in_commit_superset(
        &self,
        commit: &str,
        paths: &[String],
    ) -> Result<Vec<(usize, String)>, GitError>;

    /// Returns all lines of `path` at `reference` (e.g. `"main"`, `"HEAD"`) as
    /// `(1-based_line_no, content)` pairs, equivalent to `git show
    /// <reference>:<path>` split on `\n`. `Err` means git did not show it: the
    /// path is missing on that ref, or git failed. Trailing newlines produce no
    /// spurious empty entry (a file ending with `\n` returns the same line count
    /// as its logical line count).
    ///
    /// Used by P2's recycled-commit fallback: when `done_provenance.commit` is
    /// set but NOT reachable from `main` (gc'd / recycled SHA), the full-file
    /// content scan on `main` serves as a last-resort recall path.
    fn file_lines_on(&self, reference: &str, path: &str) -> Result<Vec<(usize, String)>, GitError>;

    /// `Ok(true)` iff `commit` is an ancestor of `branch` (reachable from it),
    /// `Ok(false)` iff git answered that it is not, equivalent to `git
    /// merge-base --is-ancestor <commit> <branch>` (exit 0 = ancestor, exit 1 =
    /// not). Used by P5's scope-extension to corroborate a merged task whose
    /// runs.db task_completed event is missing. `Err` means git did not answer:
    /// a spawn failure, a non-repo, or an object git does not know (exit 128),
    /// which is why an unknown commit is `Err` rather than `Ok(false)`.
    fn is_ancestor(&self, commit: &str, branch: &str) -> Result<bool, GitError>;

    /// Equivalent of `git -C <root> ls-files`: every tracked file path,
    /// root-relative, in git's listing order. The tree-enumerating detectors
    /// scan these paths and read their content from the working tree.
    ///
    /// Never fails soft: a git failure is [`EnumerationError::Git`] and a
    /// listing of nothing is [`EnumerationError::Empty`], so no caller can
    /// mistake a tree it could not see for a clean one.
    fn ls_files(&self) -> Result<TrackedFiles, EnumerationError>;

    /// Equivalent of `git log -1 --format=<LOG_GREP_FORMAT> -- <path>`:
    /// `Ok(Some(GitCommit))` if the path has any git history (including paths
    /// that were deleted — the `--` ensures the path is treated as a pathspec
    /// even after deletion), `Ok(None)` when git answered that the path never
    /// existed in the repository. `Err` means git did not answer (spawn error,
    /// non-zero exit, non-UTF-8 output), which is not evidence of either.
    ///
    /// Implementation note: uses [`LOG_GREP_FORMAT`] (`%H%x09%s`) and the
    /// same `splitn(2, '\t')` parse as [`log_grep`], keeping the two seam
    /// methods consistent.
    fn last_commit_for_path(&self, path: &str) -> Result<Option<GitCommit>, GitError>;

    /// Equivalent of `git show -M --name-status --format= <sha>`: given a
    /// commit that touched `path`, returns `Some(new_path)` iff that commit
    /// RENAMED `path`, i.e. its name-status output carries an `R` line whose
    /// old side is exactly `path`. Used by the ζ inverse lane to tell a
    /// renamed-not-deleted `metadata.files` citation from a genuine deletion,
    /// on the commit [`last_commit_for_path`](GitOps::last_commit_for_path)
    /// already resolved.
    ///
    /// `Ok(None)` when git answered and the commit renamed nothing away from
    /// `path`:
    ///   1. No `R` line whose old side equals `path` (a genuine delete prints
    ///      only `D\t<path>`; a modification prints `M\t<path>`).
    ///   2. A **merge** commit: `git show` defaults to `--cc`, which prints no
    ///      diff for a merge at all (measured), so a rename landed directly in
    ///      a merge degrades to the deleted kind rather than being mislabelled.
    ///
    /// `Err` means git did not answer — a spawn failure, a non-zero exit (e.g.
    /// `fatal: bad object` from an unreachable/recycled sha), or non-UTF-8
    /// output.
    ///
    /// Implementation note: `-M` is passed explicitly rather than relying on
    /// git's `diff.renames` default, because a user or global
    /// `diff.renames=false` would otherwise silently disable detection. Copies
    /// (`C` status) are deliberately not resolved — only `-M` is passed.
    fn rename_target_for_path(&self, path: &str, sha: &str) -> Result<Option<String>, GitError>;
}

/// Production [`GitOps`] impl that shells out to `git`. Untested by the
/// slice-1 integration suite (see `MockGitOps` for the test seam) — kept
/// minimal so the eventual T-4 CLI can construct one and call
/// [`p5_phantom_done::check_pre_done`](crate::p5_phantom_done::check_pre_done).
///
/// # Invariants
///
/// **Construct exactly once per `project_root`.** The private
/// `gitignore_unavailable` field is a per-instance `AtomicBool` that
/// short-circuits all subsequent
/// [`is_gitignored`](GitOps::is_gitignored) calls after the first
/// unrecoverable `git check-ignore` exit, so a task with N files against
/// a broken git repo emits at most one
/// `reify-audit: git check-ignore exited …` breadcrumb rather than N
/// copies of the same line. It is a BREADCRUMB budget, not a cached
/// answer: a short-circuited call returns `Err` like the one that latched
/// it, silently.
///
/// This dedup is silently defeated by constructing a fresh [`RealGitOps`]
/// per task, per file, or per worker: each new instance starts with a
/// cleared flag and re-emits the breadcrumb on its first failing call.
/// The CLI binary (`bin/reify-audit.rs`) constructs exactly one
/// [`RealGitOps`] per invocation and threads it through [`AuditContext`](crate::AuditContext)
/// for every detector; future callers MUST preserve this single-instance
/// discipline.
///
/// The multi-file regression test
/// `cli::git_check_ignore_breadcrumb_dedups_across_files`
/// (`tests/cli.rs`) pins the user-visible signal: with N≥2 files in a
/// non-git directory, exactly one breadcrumb appears in stderr.
///
/// # History snapshot (opt-in, for sweeps)
///
/// [`RealGitOps::with_history_snapshot`] lets one instance answer three
/// questions about a branch from memory instead of forking per question:
/// [`is_ancestor`](GitOps::is_ancestor) and
/// [`log_grep`](GitOps::log_grep) against that branch, and
/// [`changed_paths_in_commit`](GitOps::changed_paths_in_commit) for a commit
/// reachable from it. A whole-corpus sweep asks them thousands of times, and
/// each fork walks the branch's history again.
///
/// Each answer is exactly what the per-call command would have given when the
/// snapshot was taken, and anything the snapshot cannot answer exactly — an
/// abbreviated SHA, a commit it does not hold, a non-literal pattern, a root
/// commit — still forks. The two dumps it reads are loaded lazily, each on the
/// first question that needs it, so a run that never asks pays nothing; a
/// dump that fails to load or parse costs one breadcrumb and leaves every
/// question it would have answered forking as before.
///
/// The snapshot is point-in-time. The first question that needs it resolves
/// the branch to one tip commit, and both dumps read history from that commit,
/// so the snapshot's own answers agree with each other however the branch
/// moves during the run. A question that forks asks about the LIVE branch, so
/// it can see a commit that landed after the tip and the snapshot's answers
/// cannot. A short single-task run should not opt in, since one dump costs
/// more than the handful of forks it would replace.
pub struct RealGitOps {
    /// Working directory passed as `git -C <dir>` to every invocation.
    pub project_root: PathBuf,
    /// Set to `true` the first time `is_gitignored` encounters a genuine
    /// non-0/1 exit status from `git check-ignore` (exit code other than 0 or
    /// 1). Subsequent calls short-circuit to `Err` silently, so a task with N
    /// files against a broken git repo emits at most one breadcrumb rather than
    /// N copies of the same line. `Err`, not `Ok(false)`: the flag budgets the
    /// breadcrumb and makes no claim that the answer is known.
    ///
    /// A spawn-level `Err` (EAGAIN/ENOMEM transient) does **not** latch this
    /// flag — a transient OS failure is not evidence that `git check-ignore` is
    /// permanently broken for this repo.
    ///
    /// Invariant: per-instance — see [`RealGitOps`] doc for the
    /// single-instance construction requirement that makes this budget
    /// meaningful in production.
    gitignore_unavailable: AtomicBool,
    /// The opt-in history snapshot; see the type doc.
    history: Option<HistorySnapshot>,
    /// Number of `spawn_once` invocations to fail with a synthetic
    /// `Err(WouldBlock)` before delegating to a real `git` subprocess.
    /// Mirrors the `gitignore_unavailable` interior-mutability pattern.
    /// Compiled out of production builds entirely.
    #[cfg(any(test, feature = "test-support"))]
    inject_spawn_failures: AtomicUsize,
}

/// The `+` lines of every [`GitOps::diff_added_lines_in_commit`] of `commit`
/// over `paths`, concatenated in order: the exact union, and so a valid answer
/// to [`GitOps::added_lines_in_commit_superset`]. `Err` when any per-path diff
/// went unanswered.
#[cfg(any(test, feature = "test-support"))]
fn per_path_added_lines<G: GitOps + ?Sized>(
    git: &G,
    commit: &str,
    paths: &[String],
) -> Result<Vec<(usize, String)>, GitError> {
    let mut lines = Vec::new();
    for p in paths {
        lines.extend(git.diff_added_lines_in_commit(commit, p)?);
    }
    Ok(lines)
}

/// The [`GitError`] for `git <args…>` failing with `stderr`.
fn git_error(args: &[&str], stderr: impl Into<String>) -> GitError {
    GitError {
        command: args.join(" "),
        stderr: stderr.into(),
    }
}

/// The [`GitError`] for a `git check-ignore` question not asked because an
/// earlier one latched [`RealGitOps`]'s breadcrumb budget.
fn gitignore_latched(args: &[&str]) -> GitError {
    git_error(
        args,
        "not run: git check-ignore previously failed in this repository",
    )
}

/// Parse the `+` lines from a unified diff (`git diff` stdout) into
/// `(new_side_line_no, content)` pairs, with the leading `+` stripped.
/// Line numbers track the new-file side (the `+c` field of each
/// `@@ -a,b +c,d @@` hunk header). Shared by [`RealGitOps::diff_added_lines`]
/// and [`RealGitOps::diff_added_lines_in_commit`] to avoid duplicating ~20 lines.
fn parse_added_lines(stdout: &str) -> Vec<(usize, String)> {
    let mut result = Vec::new();
    let mut new_line: usize = 0;
    let mut in_hunk = false;
    for line in stdout.lines() {
        if line.starts_with("@@ ") {
            in_hunk = true;
            // Parse "@@ -a,b +c,d @@" to extract c (new-file start line).
            if let Some(plus_pos) = line.find(" +") {
                let rest = &line[plus_pos + 2..];
                let delim = rest.find([',', ' ']).unwrap_or(rest.len());
                if let Ok(c) = rest[..delim].parse::<usize>() {
                    // Set counter so first context/+ line yields c.
                    new_line = c.saturating_sub(1);
                }
            }
        } else if !in_hunk {
            // Pre-hunk header lines (diff/index/---/+++ headers): skip.
        } else if let Some(stripped) = line.strip_prefix('+') {
            new_line += 1;
            result.push((new_line, stripped.to_string()));
        } else if line.starts_with('-') {
            // Removed line: new-side counter does not advance.
        } else if line.starts_with('\\') {
            // "\ No newline at end of file" — ignore.
        } else {
            // Context line (starts with ' '): both sides advance.
            new_line += 1;
        }
    }
    result
}

/// Extract the rename TARGET of `old_path` from `git show -M --name-status
/// --format= <sha>` stdout: the third TAB-separated field of the `R` line
/// whose second field is exactly `old_path`.
///
/// Pure (no I/O) so the parse can be unit-tested against the measured real
/// shapes; [`RealGitOps::rename_target_for_path`] supplies the stdout.
///
/// The only shape that yields `Some` is a status field of `R` followed by
/// zero or more ASCII digits (git's similarity score, e.g. `R100`) whose OLD
/// side matches. That exactness is the safety property: a bare
/// `starts_with('R')` would let a future status letter false-match, and
/// requiring the old side to match keeps the relation from being inverted
/// (querying a rename's TARGET must not resolve).
fn parse_rename_target(stdout: &str, old_path: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let mut fields = line.split('\t');
        // Status: `R` + similarity score (`R100`, `R087`); reject `D`, `M`,
        // `A`, `C…`, and any hypothetical future `R`-prefixed letter.
        let score = fields.next()?.strip_prefix('R')?;
        if !score.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        // Old side must be the cited path; new side is the answer.
        if fields.next()? != old_path {
            return None;
        }
        let new_path = fields.next()?;
        if new_path.is_empty() {
            return None;
        }
        Some(new_path.to_string())
    })
}

/// One branch's history as of one tip commit, each part loaded on first need.
/// `None` inside a loaded cell records a load that failed, so it is not
/// retried.
struct HistorySnapshot {
    branch: String,
    /// The commit `branch` named when the snapshot was first needed. Every
    /// dump reads history from it, so the parts agree with each other however
    /// `branch` moves later.
    tip: OnceLock<Option<String>>,
    messages: OnceLock<Option<BranchMessages>>,
    changes: OnceLock<Option<FirstParentChanges>>,
}

impl RealGitOps {
    pub fn new(project_root: impl Into<PathBuf>) -> Self {
        Self {
            project_root: project_root.into(),
            gitignore_unavailable: AtomicBool::new(false),
            history: None,
            #[cfg(any(test, feature = "test-support"))]
            inject_spawn_failures: AtomicUsize::new(0),
        }
    }

    /// Answer ancestry, message grep and per-commit changed paths for
    /// `branch` from a point-in-time snapshot of its history. See the type
    /// doc's "History snapshot" section.
    pub fn with_history_snapshot(mut self, branch: &str) -> Self {
        self.history = Some(HistorySnapshot {
            branch: branch.to_string(),
            tip: OnceLock::new(),
            messages: OnceLock::new(),
            changes: OnceLock::new(),
        });
        self
    }

    /// The commit `history`'s dumps read from, resolving its branch on first
    /// need, or `None` when that failed.
    fn snapshot_tip<'h>(&self, history: &'h HistorySnapshot) -> Option<&'h str> {
        history
            .tip
            .get_or_init(|| {
                let argv = tip_argv(&history.branch);
                self.load_history_part(&history.branch, "tip", &argv, |raw| parse_tip(&raw))
            })
            .as_deref()
    }

    /// The snapshot's messages of `branch`, loading them on first need, or
    /// `None` when there is no snapshot of `branch` or it failed to load.
    fn snapshot_messages(&self, branch: &str) -> Option<&BranchMessages> {
        let history = self.history.as_ref().filter(|h| h.branch == branch)?;
        history
            .messages
            .get_or_init(|| {
                let argv = BranchMessages::argv(self.snapshot_tip(history)?);
                self.load_history_part(&history.branch, "messages", &argv, |raw| {
                    BranchMessages::parse(&raw)
                })
            })
            .as_ref()
    }

    /// The snapshot's first-parent changed paths, loading them on first need,
    /// or `None` when there is no snapshot or it failed to load.
    fn snapshot_changes(&self) -> Option<&FirstParentChanges> {
        let history = self.history.as_ref()?;
        history
            .changes
            .get_or_init(|| {
                let argv = FirstParentChanges::argv(self.snapshot_tip(history)?);
                self.load_history_part(&history.branch, "changed paths", &argv, |raw| {
                    let dump = String::from_utf8(raw)
                        .map_err(|_| "git output not valid UTF-8".to_string())?;
                    FirstParentChanges::parse(&dump)
                })
            })
            .as_ref()
    }

    /// Run one history dump and parse it, or emit ONE breadcrumb and return
    /// `None` so every question it would have answered forks instead.
    fn load_history_part<T>(
        &self,
        branch: &str,
        part: &str,
        argv: &[String],
        parse: impl FnOnce(Vec<u8>) -> Result<T, String>,
    ) -> Option<T> {
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        let loaded = self
            .run_raw(&argv)
            .map_err(|e| e.to_string())
            .and_then(parse);
        loaded.map_or_else(
            |e| {
                eprintln!(
                    "reify-audit: git history snapshot of {branch} ({part}) unavailable in {}: \
                     {e}; falling back to one git call per question",
                    self.project_root.display()
                );
                None
            },
            Some,
        )
    }

    /// Inject `n` transient spawn failures into the next `n` `spawn_once`
    /// calls.  Each call that fires returns
    /// `Err(io::ErrorKind::WouldBlock, "injected transient spawn failure (EAGAIN)")`.
    ///
    /// Mirrors the `gitignore_unavailable` interior-mutability pattern with
    /// `Ordering::Relaxed` — safe because a single-threaded integration test
    /// drives the injection.
    ///
    /// Compiled out of production builds entirely
    /// (`#[cfg(any(test, feature = "test-support"))]`).
    #[cfg(any(test, feature = "test-support"))]
    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn fail_next_spawns(&self, n: usize) {
        self.inject_spawn_failures.store(n, Ordering::Relaxed);
    }

    /// Spawn a single `git -C <root> <args…>` invocation and return its
    /// `Output`.
    ///
    /// Under `#[cfg(any(test, feature = "test-support"))]`, if
    /// `inject_spawn_failures > 0`, decrements the counter and returns a
    /// synthetic `Err(WouldBlock)` simulating an EAGAIN transient OS failure,
    /// without touching a real subprocess.  Production builds delegate
    /// unconditionally to `Command::output()`.
    fn spawn_once(&self, args: &[&str]) -> std::io::Result<std::process::Output> {
        #[cfg(any(test, feature = "test-support"))]
        {
            let remaining = self.inject_spawn_failures.load(Ordering::Relaxed);
            if remaining > 0 {
                self.inject_spawn_failures.store(remaining - 1, Ordering::Relaxed);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "injected transient spawn failure (EAGAIN)",
                ));
            }
        }
        reify_git_env::command(&self.project_root)
            .args(args)
            .output()
    }

    /// Spawn a `git` invocation with bounded retry on transient OS-level spawn
    /// failures (`Command::output()` returns `Err`).
    ///
    /// Retries up to `MAX_ATTEMPTS - 1` times with a linearly-increasing
    /// short backoff (50 ms, 100 ms; ~150 ms total) when `spawn_once` returns `Err`.
    /// Returns `Ok` immediately on the first successful spawn, regardless of the
    /// git exit code (a non-zero exit is an `Ok` result whose status is checked
    /// by `run()`).  After `MAX_ATTEMPTS` exhaustion returns the last `Err`.
    ///
    /// Why retry on ANY `Err` (not just `WouldBlock`/`OutOfMemory`):
    ///   `Command::output()` returns `Err` ONLY when the process could not be
    ///   started or its output collected — the EAGAIN/ENOMEM class.  Once git
    ///   actually runs, `output()` is `Ok` regardless of exit code.  Filtering
    ///   by `ErrorKind` risks under-matching host-specific transient errnos.
    ///   The only cost of the broader match is bounded extra latency on a truly
    ///   permanent error (e.g. `git` not on PATH), which already fails degraded.
    fn spawn_with_retry(&self, args: &[&str]) -> std::io::Result<std::process::Output> {
        const MAX_ATTEMPTS: u32 = 3;
        let mut last_err = None;
        for attempt in 0..MAX_ATTEMPTS {
            match self.spawn_once(args) {
                Ok(out) => return Ok(out),
                Err(e) => {
                    last_err = Some(e);
                    if attempt + 1 < MAX_ATTEMPTS {
                        std::thread::sleep(std::time::Duration::from_millis(
                            50 * u64::from(attempt + 1),
                        ));
                    }
                }
            }
        }
        // Unreachable without exhausting the loop, but satisfies the type-checker.
        Err(last_err.expect("at least one attempt was made"))
    }

    /// Run a git command and return its stdout, or the [`GitError`] saying
    /// why it did not answer. Three failure modes, each a `stderr` text:
    ///   1. `Command::output()` failed (spawn error, all retries exhausted) →
    ///      "spawn failed: …"
    ///   2. Non-zero exit status → git's trimmed stderr, or "exited with
    ///      status N" when it printed none
    ///   3. Non-UTF-8 stdout → "output not valid UTF-8"
    ///
    /// Transient OS-level spawn failures (EAGAIN / ENOMEM) are retried
    /// transparently by `spawn_with_retry`.  The happy path (first `Ok`)
    /// pays zero added latency.
    fn run(&self, args: &[&str]) -> Result<String, GitError> {
        String::from_utf8(self.run_raw(args)?)
            .map_err(|_| git_error(args, "output not valid UTF-8"))
    }

    /// [`RealGitOps::run`] without the UTF-8 decode: failure modes 1 and 2
    /// only, and stdout as raw bytes.
    fn run_raw(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        let out = self
            .spawn_with_retry(args)
            .map_err(|e| git_error(args, format!("spawn failed: {e}")))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stderr = match stderr.trim() {
                "" => match out.status.code() {
                    Some(code) => format!("exited with status {code}"),
                    None => "killed by a signal".to_string(),
                },
                trimmed => trimmed.to_string(),
            };
            return Err(git_error(args, stderr));
        }
        Ok(out.stdout)
    }

    /// `git rev-parse HEAD` — the working tree's current commit sha.
    ///
    /// Routed through `run` (hence `spawn_with_retry`) rather than spawning
    /// `git` directly, so a transient OS-level spawn failure — the EAGAIN /
    /// ENOMEM class that was the root cause of the #4800 flake, and that this
    /// project's CPU-load management makes a live possibility — is retried
    /// instead of surfacing to the caller as a hard failure. The caller (the
    /// jcodemunch §4.3 freshness gate) turns an `Err` here into a refusal of
    /// the whole run, so an unretried fork failure would abort an audit with a
    /// message blaming index freshness — a misleading diagnosis for a
    /// transient the retry absorbs.
    ///
    /// `run` also inherits `reify_git_env::command`'s sanitization, which is
    /// load-bearing here: an inherited `GIT_DIR` / `GIT_WORK_TREE` makes
    /// `git -C <root>` report a DIFFERENT repository, and a HEAD read from the
    /// wrong repo would make the freshness comparison silently meaningless.
    ///
    /// Errors on a failed rev-parse (not a repo, unborn HEAD) and on an empty
    /// sha, which no healthy invocation produces.
    pub fn head_sha(&self) -> Result<String, String> {
        let sha = self
            .run(&["rev-parse", "HEAD"])
            .map_err(|e| e.to_string())?
            .trim()
            .to_string();
        if sha.is_empty() {
            return Err(format!(
                "`git rev-parse HEAD` produced no sha in {}",
                self.project_root.display()
            ));
        }
        Ok(sha)
    }

    /// Run a git command, emitting a `reify-audit:` breadcrumb on failure and
    /// PRESERVING the error for callers that must distinguish "git answered
    /// no" from "git failed".
    ///
    /// `label` is the human-readable git subcommand used in the breadcrumb
    /// (e.g. `"log --grep"`, `"diff --name-only"`, `"diff"`).
    fn run_warned(&self, label: &str, args: &[&str]) -> Result<String, GitError> {
        self.run(args).inspect_err(|e| {
            eprintln!(
                "reify-audit: git {} failed in {}: {}",
                label,
                self.project_root.display(),
                e.stderr
            );
        })
    }

    /// One `git check-ignore --stdin -z` over `paths`, returning its stdout:
    /// each path git reports ignored, echoed exactly as given, NUL-terminated.
    /// `Err` unless git ran and exited 0 (some ignored) or 1 (none).
    ///
    /// The paths are written from a scoped thread while this one collects
    /// stdout, so a full stdout pipe cannot deadlock the write.
    fn check_ignore_batch(&self, paths: &[String]) -> Result<Vec<u8>, GitError> {
        const ARGS: [&str; 3] = ["check-ignore", "--stdin", "-z"];
        let mut child = reify_git_env::command(&self.project_root)
            .args(ARGS)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| git_error(&ARGS, format!("spawn failed: {e}")))?;
        let mut stdin = child.stdin.take().expect("stdin was piped");
        let (written, output) = std::thread::scope(|scope| {
            let writer = scope.spawn(move || {
                paths.iter().try_for_each(|p| {
                    stdin
                        .write_all(p.as_bytes())
                        .and_then(|()| stdin.write_all(b"\0"))
                })
            });
            let output = child.wait_with_output();
            (writer.join(), output)
        });
        let output = output.map_err(|e| git_error(&ARGS, format!("wait failed: {e}")))?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err(git_error(
                &ARGS,
                format!(
                    "exited {:?}: {}",
                    output.status.code(),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            ));
        }
        match written {
            Ok(Ok(())) => Ok(output.stdout),
            Ok(Err(e)) => Err(git_error(
                &ARGS,
                format!("writing paths to git failed: {e}"),
            )),
            Err(_) => Err(git_error(&ARGS, "the path writer panicked")),
        }
    }
}

/// The non-empty lines of `stdout`, one path each.
fn listed_paths(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

impl GitOps for RealGitOps {
    fn log_grep(&self, branch: &str, pattern: &str) -> Result<Vec<GitCommit>, GitError> {
        if let Some(hits) = self
            .snapshot_messages(branch)
            .and_then(|messages| messages.grep_literal(pattern))
        {
            return Ok(hits
                .into_iter()
                .map(|(sha, subject)| GitCommit {
                    sha: sha.to_string(),
                    subject: subject.to_string(),
                })
                .collect());
        }
        let stdout = self.run_warned(
            "log --grep",
            &[
                "log",
                branch,
                &format!("--grep={}", pattern),
                &format!("--format={}", LOG_GREP_FORMAT),
            ],
        )?;
        Ok(stdout
            .lines()
            .filter_map(|l| {
                let mut parts = l.splitn(2, '\t');
                let sha = parts.next()?.to_string();
                let subject = parts.next().unwrap_or("").to_string();
                Some(GitCommit { sha, subject })
            })
            .collect())
    }

    fn diff_changed_paths(&self, from: &str, to: &str) -> Result<Vec<String>, GitError> {
        // `--no-renames`: see `changed_paths_in_commit` below for the full
        // rationale. This seam has the identical exposure — it is the arm
        // `changed_paths_for_claim` takes for the un-landed branch-tip case.
        let stdout = self.run_warned(
            "diff --name-only",
            &[
                "diff",
                "--name-only",
                "--no-renames",
                &format!("{}..{}", from, to),
            ],
        )?;
        Ok(listed_paths(&stdout))
    }

    fn changed_paths_in_commit(&self, commit: &str) -> Result<Vec<String>, GitError> {
        if let Some(paths) = self
            .snapshot_changes()
            .and_then(|changes| changes.changed_paths(commit))
        {
            return Ok(paths.to_vec());
        }
        //
        // `--no-renames` is load-bearing, not cosmetic. `diff.renames` has
        // defaulted to true since git 2.9 and this repo sets no override, so a
        // detected rename collapses to the DESTINATION path alone and the
        // source vanishes from the listing. The consumers of this seam only
        // ever SUBTRACT from the pre-done gate's "absent from main" set, so a
        // task declaring its pre-rename path would find that path neither
        // tracked on main (renamed away) nor in its landing commit's delta
        // (detection hid it) — a refused flip for work that did land. Widening
        // a rename back to both paths cannot manufacture a refusal, and it
        // cannot over-accept either: the rename really did touch both.
        //
        // Scope boundary: `diff_added_lines_in_commit` deliberately does NOT
        // take this flag — see its own comment.
        let stdout = self.run_warned(
            "diff --name-only",
            &[
                "diff",
                "--name-only",
                "--no-renames",
                &format!("{}^1..{}", commit, commit),
            ],
        )?;
        Ok(listed_paths(&stdout))
    }

    fn is_gitignored(&self, path: &str) -> Result<bool, GitError> {
        // `git check-ignore` exit code 0 = ignored, 1 = not ignored.
        // Any other outcome (spawn error, exit code other than 0/1) is a git
        // failure — log a breadcrumb and report the question as unanswered.
        //
        // `--` is load-bearing: `metadata.files` is hand-authored and
        // unescaped, so an entry beginning with `-` would otherwise be parsed
        // as an option and exit 129.
        //
        // Use `.output()` (not `.status()`) to capture git's own stderr so
        // that "fatal: not a git repository" and similar diagnostics do not
        // leak to *our* process's stderr and corrupt the machine-readable
        // JSON output written there by the CLI dispatcher.
        //
        // Once a genuine non-0/1 exit status is observed (Ok arm with bad
        // code), `gitignore_unavailable` is latched so subsequent calls
        // short-circuit without forking git again — a task with N files
        // against a broken repo emits at most one breadcrumb rather than N
        // identical lines.  The latch budgets the BREADCRUMB only: a
        // short-circuited call is still an unanswered question and returns
        // `Err`, never `Ok(false)`.  A spawn-level Err (EAGAIN/ENOMEM
        // transient) does NOT latch the flag: a transient OS failure is not
        // evidence that git check-ignore is permanently broken for this repo.
        let args = ["check-ignore", "--quiet", "--", path];
        if self.gitignore_unavailable.load(Ordering::Relaxed) {
            return Err(gitignore_latched(&args));
        }
        // Intentionally calls Command::output() directly rather than going
        // through spawn_with_retry.  This seam has its own per-session
        // AtomicBool dedup latch (gitignore_unavailable) that a retry loop
        // would complicate; a spawn-level transient EAGAIN here already does
        // NOT set the latch (see Err branch below), so recovery is possible
        // on the next call.  The shell-layer run_audit retry in the PTODO infra
        // test provides defense-in-depth against persistent spawn pressure.
        match reify_git_env::command(&self.project_root)
            .args(args)
            .output()
        {
            Ok(out) if out.status.code() == Some(0) => Ok(true),
            Ok(out) if out.status.code() == Some(1) => Ok(false),
            Ok(out) => {
                self.gitignore_unavailable.store(true, Ordering::Relaxed);
                eprintln!(
                    "reify-audit: git check-ignore exited {:?} in {}",
                    out.status.code(),
                    self.project_root.display()
                );
                Err(git_error(&args, format!("exited {:?}", out.status.code())))
            }
            Err(e) => {
                // Spawn failure (EAGAIN/ENOMEM under load) — do NOT latch
                // `gitignore_unavailable`.  A transient spawn error is not
                // evidence that git check-ignore is permanently unavailable;
                // latching here would silently disable ignore-filtering for
                // the entire session after a single resource blip.  Only a
                // genuine non-0/1 exit status (above) warrants the dedup latch.
                eprintln!(
                    "reify-audit: git check-ignore failed in {}: {}",
                    self.project_root.display(),
                    e
                );
                Err(git_error(&args, format!("spawn failed: {e}")))
            }
        }
    }

    /// One batched `git check-ignore --stdin -z` instead of one fork per path.
    ///
    /// `Err` without forking when the batch cannot stand in for the per-path
    /// calls exactly: the breadcrumb budget is already latched (every per-path
    /// answer is then `Err`), or a path holds a NUL (it could not be one stdin
    /// record). The batch itself never latches `gitignore_unavailable`, so a
    /// caller that falls back to per-path calls keeps their budget and
    /// breadcrumb.
    fn is_gitignored_each(&self, paths: &[String]) -> Result<Vec<bool>, GitError> {
        const ARGS: [&str; 3] = ["check-ignore", "--stdin", "-z"];
        if paths.is_empty() {
            return Ok(vec![]);
        }
        if self.gitignore_unavailable.load(Ordering::Relaxed) {
            return Err(gitignore_latched(&ARGS));
        }
        if paths.iter().any(|p| p.contains('\0')) {
            return Err(git_error(
                &ARGS,
                "a path holds a NUL, so it cannot be one stdin record",
            ));
        }
        let stdout = self.check_ignore_batch(paths).inspect_err(|e| {
            eprintln!(
                "reify-audit: batched git check-ignore --stdin failed in {}: {}",
                self.project_root.display(),
                e.stderr
            );
        })?;
        let ignored: HashSet<&[u8]> = stdout.split(|&b| b == 0).collect();
        Ok(paths
            .iter()
            .map(|p| ignored.contains(p.as_bytes()))
            .collect())
    }

    fn path_tracked_on(&self, branch: &str, path: &str) -> Result<bool, GitError> {
        self.run_warned("ls-tree", &["ls-tree", branch, "--", path])
            .map(|stdout| !stdout.trim().is_empty())
    }

    fn is_ancestor(&self, commit: &str, branch: &str) -> Result<bool, GitError> {
        if self
            .snapshot_messages(branch)
            .is_some_and(|messages| messages.contains(commit))
        {
            return Ok(true);
        }
        // exit 0 = ancestor; exit 1 = not an ancestor; anything else (128 for
        // a bad object or a non-repo) is git not answering. Its stderr is
        // captured, never leaked into our own stderr, and no breadcrumb is
        // written: an unknown commit is a routine question in a sweep.
        let args = ["merge-base", "--is-ancestor", commit, branch];
        let out = self
            .spawn_with_retry(&args)
            .map_err(|e| git_error(&args, format!("spawn failed: {e}")))?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            code => Err(git_error(
                &args,
                format!(
                    "exited {code:?}: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            )),
        }
    }

    fn diff_added_lines(
        &self,
        from: &str,
        to: &str,
        path: &str,
    ) -> Result<Vec<(usize, String)>, GitError> {
        let stdout =
            self.run_warned("diff", &["diff", &format!("{}..{}", from, to), "--", path])?;
        Ok(parse_added_lines(&stdout))
    }

    fn diff_added_lines_in_commit(
        &self,
        commit: &str,
        path: &str,
    ) -> Result<Vec<(usize, String)>, GitError> {
        // `<commit>^1..<commit>` is the first-parent diff of the merge commit:
        //   - M^1 = pre-merge main tip
        //   - M   = merged result
        // This yields exactly the task's net delta on `path`.
        //
        // Deliberately NOT `--no-renames`, unlike the two `--name-only` path
        // listing seams above. This is a pathspec-scoped CONTENT diff on P2's
        // provenance path, not on the pre-done gate path, and `--no-renames`
        // here would re-render a pure move as a whole-file add — a behaviour
        // change with no defect behind it. Do not "finish the job".
        let range = format!("{}^1..{}", commit, commit);
        let stdout = self.run_warned("diff (commit)", &["diff", &range, "--", path])?;
        Ok(parse_added_lines(&stdout))
    }

    fn added_lines_in_commit_superset(
        &self,
        commit: &str,
        paths: &[String],
    ) -> Result<Vec<(usize, String)>, GitError> {
        // No paths would be an unrestricted diff; the contract is the union of
        // no per-path diffs, which is empty.
        if paths.is_empty() {
            return Ok(vec![]);
        }
        // A multi-file patch carries per-file header lines after its first
        // hunk, which `parse_added_lines` reads as hunk lines. They only add
        // entries (`+++ b/<path>` as `++ b/<path>`) and never drop a real `+`
        // line, so the superset contract holds; line numbers past the first
        // file are not meaningful, which the contract already disclaims.
        let range = format!("{commit}^1..{commit}");
        let mut args = vec!["diff", "--no-renames", range.as_str(), "--"];
        args.extend(paths.iter().map(String::as_str));
        self.run_warned("diff --no-renames (commit)", &args)
            .map(|stdout| parse_added_lines(&stdout))
    }

    fn file_lines_on(&self, reference: &str, path: &str) -> Result<Vec<(usize, String)>, GitError> {
        // `git show <reference>:<path>` prints the file at that ref.
        let spec = format!("{}:{}", reference, path);
        let stdout = self.run_warned("show", &["show", &spec])?;
        Ok(stdout
            .lines()
            .enumerate()
            .map(|(i, l)| (i + 1, l.to_string()))
            .collect())
    }

    fn ls_files(&self) -> Result<TrackedFiles, EnumerationError> {
        let stdout = self
            .run_warned("ls-files", &["ls-files"])
            .map_err(EnumerationError::Git)?;
        TrackedFiles::new(listed_paths(&stdout))
    }

    fn last_commit_for_path(&self, path: &str) -> Result<Option<GitCommit>, GitError> {
        // `git log -1 --format=<F> -- <path>` returns the most recent commit
        // touching `path` (including deletions). The `--` separator ensures
        // the path is treated as a pathspec even for files no longer present.
        let stdout = self.run_warned(
            "log -1 (path)",
            &["log", "-1", &format!("--format={}", LOG_GREP_FORMAT), "--", path],
        )?;
        let line = stdout.trim();
        if line.is_empty() {
            // Path never existed → no history.
            return Ok(None);
        }
        let (sha, subject) = line.split_once('\t').unwrap_or((line, ""));
        Ok(Some(GitCommit {
            sha: sha.to_string(),
            subject: subject.to_string(),
        }))
    }

    fn rename_target_for_path(&self, path: &str, sha: &str) -> Result<Option<String>, GitError> {
        // `git show -M --name-status --format= <sha>` prints one status line
        // per path the commit touched, with rename detection ON. `--format=`
        // suppresses the commit header so only status lines remain, and `-M`
        // is explicit so a user/global `diff.renames=false` cannot silently
        // disable detection.
        let stdout = self.run_warned(
            "show -M --name-status",
            &["show", "-M", "--name-status", "--format=", sha],
        )?;
        Ok(parse_rename_target(&stdout, path))
    }
}

// -----------------------------------------------------------------------
// Test-support seam
// -----------------------------------------------------------------------

/// HashMap-backed [`GitOps`] for tests. Gated behind `feature = "test-support"`
/// so it never pollutes the production public API. The crate self-pulls this
/// feature in its own `[dev-dependencies]` so integration tests in
/// `tests/p5.rs` see it; downstream crates wanting to construct one for
/// their own tests should depend on `reify-audit` with the feature enabled.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default)]
pub struct MockGitOps {
    log_grep: HashMap<(String, String), Vec<GitCommit>>,
    diff_changed_paths: HashMap<(String, String), Vec<String>>,
    changed_paths_in_commit: HashMap<String, Vec<String>>,
    is_gitignored: HashMap<String, bool>,
    /// Simulated `git check-ignore` FAILURES, keyed like `is_gitignored`. An
    /// entry here makes `is_gitignored` return `Err`, which is a different
    /// observation from `Ok(false)` — see [`GitOps::is_gitignored`].
    is_gitignored_errors: HashMap<String, String>,
    diff_added_lines: HashMap<(String, String, String), Vec<(usize, String)>>,
    diff_added_lines_in_commit: HashMap<(String, String), Vec<(usize, String)>>,
    /// Canned `added_lines_in_commit_superset` answers keyed by commit; an
    /// unseeded commit answers the per-path concatenation.
    added_lines_in_commit_superset: HashMap<String, Result<Vec<(usize, String)>, String>>,
    file_lines_on: HashMap<(String, String), Vec<(usize, String)>>,
    path_tracked_on: HashMap<(String, String), bool>,
    /// Simulated `git ls-tree` FAILURES, keyed like `path_tracked_on`. An
    /// entry here makes `path_tracked_on` return `Err`, which is a different
    /// observation from `Ok(false)` — see [`GitOps::path_tracked_on`].
    path_tracked_on_errors: HashMap<(String, String), String>,
    /// Simulated `git log --grep` FAILURES, keyed like `log_grep`.
    log_grep_errors: HashMap<(String, String), String>,
    is_ancestor: HashMap<(String, String), bool>,
    ls_files: Vec<String>,
    last_commit_for_path: HashMap<String, GitCommit>,
    rename_target_for_path: HashMap<(String, String), String>,
    /// Methods that fail whatever they are asked; see [`MockGitOps::fail`].
    failing: HashSet<GitMethod>,
    /// How many times `ls_files` was called; see [`MockGitOps::ls_files_calls`].
    ls_files_calls: AtomicUsize,
}

/// A [`GitOps`] method, named so a test can make every call of it fail.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitMethod {
    LogGrep,
    DiffChangedPaths,
    ChangedPathsInCommit,
    IsGitignored,
    IsGitignoredEach,
    PathTrackedOn,
    DiffAddedLines,
    DiffAddedLinesInCommit,
    AddedLinesInCommitSuperset,
    FileLinesOn,
    IsAncestor,
    LsFiles,
    LastCommitForPath,
    RenameTargetForPath,
}

#[cfg(any(test, feature = "test-support"))]
impl GitMethod {
    /// The [`GitError`] of this method failing with `stderr`.
    fn error(self, stderr: &str) -> GitError {
        GitError {
            command: self.command().to_string(),
            stderr: stderr.to_string(),
        }
    }

    /// The git subcommand the method runs, as a [`GitError::command`] names it.
    fn command(self) -> &'static str {
        match self {
            GitMethod::LogGrep => "log --grep",
            GitMethod::DiffChangedPaths => "diff --name-only",
            GitMethod::ChangedPathsInCommit => "diff --name-only (commit)",
            GitMethod::IsGitignored => "check-ignore",
            GitMethod::IsGitignoredEach => "check-ignore --stdin",
            GitMethod::PathTrackedOn => "ls-tree",
            GitMethod::DiffAddedLines => "diff",
            GitMethod::DiffAddedLinesInCommit => "diff (commit)",
            GitMethod::AddedLinesInCommitSuperset => "diff --no-renames (commit)",
            GitMethod::FileLinesOn => "show",
            GitMethod::IsAncestor => "merge-base --is-ancestor",
            GitMethod::LsFiles => "ls-files",
            GitMethod::LastCommitForPath => "log -1 (path)",
            GitMethod::RenameTargetForPath => "show -M --name-status",
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl MockGitOps {
    /// Make every call of `method` fail with a [`GitError`] naming its
    /// command, whatever answers are seeded for it.
    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn fail(&mut self, method: GitMethod) {
        self.failing.insert(method);
    }

    /// How many times [`GitOps::ls_files`] has been called on this mock.
    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn ls_files_calls(&self) -> usize {
        self.ls_files_calls.load(Ordering::Relaxed)
    }

    /// `Err` with the injected failure when `method` was made to [`fail`](MockGitOps::fail).
    fn injected(&self, method: GitMethod) -> Result<(), GitError> {
        if self.failing.contains(&method) {
            return Err(method.error("injected failure"));
        }
        Ok(())
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn new() -> Self {
        Self::default()
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_log_grep(&mut self, branch: &str, pattern: &str, commits: Vec<GitCommit>) {
        self.log_grep
            .insert((branch.to_string(), pattern.to_string()), commits);
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_diff_changed_paths(&mut self, from: &str, to: &str, paths: Vec<String>) {
        self.diff_changed_paths
            .insert((from.to_string(), to.to_string()), paths);
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_is_gitignored(&mut self, path: &str, ignored: bool) {
        self.is_gitignored.insert(path.to_string(), ignored);
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_diff_added_lines(
        &mut self,
        from: &str,
        to: &str,
        path: &str,
        added: Vec<(usize, String)>,
    ) {
        self.diff_added_lines
            .insert((from.to_string(), to.to_string(), path.to_string()), added);
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_path_tracked_on(&mut self, branch: &str, path: &str, present: bool) {
        self.path_tracked_on
            .insert((branch.to_string(), path.to_string()), present);
    }

    /// Make `git ls-tree <branch> -- <path>` FAIL rather than answer.
    ///
    /// Distinct from `set_path_tracked_on(.., false)`: that is git answering
    /// "not tracked", this is git not answering at all. The P5 pre-done gate
    /// must not build a blocking refusal on the latter.
    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_path_tracked_on_error(&mut self, branch: &str, path: &str, err: &str) {
        self.path_tracked_on_errors
            .insert((branch.to_string(), path.to_string()), err.to_string());
    }

    /// Make `git check-ignore -- <path>` FAIL rather than answer.
    ///
    /// Distinct from `set_is_gitignored(.., false)`: that is git answering
    /// "not ignored", this is git not answering at all. The P5 pre-done gate
    /// subtracts the ignored set from the declared set, so it must not read the
    /// latter as the former.
    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_is_gitignored_error(&mut self, path: &str, err: &str) {
        self.is_gitignored_errors
            .insert(path.to_string(), err.to_string());
    }

    /// Make `git log <branch> --grep=<pattern>` FAIL rather than answer.
    ///
    /// Distinct from `set_log_grep(.., vec![])`: that is git answering "no
    /// matching commits", this is git not answering at all.
    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_log_grep_error(&mut self, branch: &str, pattern: &str, err: &str) {
        self.log_grep_errors
            .insert((branch.to_string(), pattern.to_string()), err.to_string());
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_is_ancestor(&mut self, commit: &str, branch: &str, ancestor: bool) {
        self.is_ancestor
            .insert((commit.to_string(), branch.to_string()), ancestor);
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_diff_added_lines_in_commit(
        &mut self,
        commit: &str,
        path: &str,
        added: Vec<(usize, String)>,
    ) {
        self.diff_added_lines_in_commit
            .insert((commit.to_string(), path.to_string()), added);
    }

    /// Answer `added_lines_in_commit_superset(commit, _)` with `answer`,
    /// whatever the paths; an `Err` text is the failing command's stderr.
    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_added_lines_in_commit_superset(
        &mut self,
        commit: &str,
        answer: Result<Vec<(usize, String)>, String>,
    ) {
        self.added_lines_in_commit_superset
            .insert(commit.to_string(), answer);
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_changed_paths_in_commit(&mut self, commit: &str, paths: Vec<String>) {
        self.changed_paths_in_commit.insert(commit.to_string(), paths);
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_file_lines_on(
        &mut self,
        reference: &str,
        path: &str,
        lines: Vec<(usize, String)>,
    ) {
        self.file_lines_on
            .insert((reference.to_string(), path.to_string()), lines);
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_ls_files(&mut self, files: Vec<String>) {
        self.ls_files = files;
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_last_commit_for_path(&mut self, path: &str, commit: GitCommit) {
        self.last_commit_for_path.insert(path.to_string(), commit);
    }

    // G-allow: test-support fixture (feature = "test-support"); not consumed in production builds
    pub fn set_rename_target_for_path(&mut self, path: &str, sha: &str, target: &str) {
        self.rename_target_for_path
            .insert((path.to_string(), sha.to_string()), target.to_string());
    }
}

#[cfg(any(test, feature = "test-support"))]
impl GitOps for MockGitOps {
    fn log_grep(&self, branch: &str, pattern: &str) -> Result<Vec<GitCommit>, GitError> {
        self.injected(GitMethod::LogGrep)?;
        let key = (branch.to_string(), pattern.to_string());
        if let Some(err) = self.log_grep_errors.get(&key) {
            return Err(GitMethod::LogGrep.error(err));
        }
        Ok(self.log_grep.get(&key).cloned().unwrap_or_default())
    }

    fn diff_changed_paths(&self, from: &str, to: &str) -> Result<Vec<String>, GitError> {
        self.injected(GitMethod::DiffChangedPaths)?;
        Ok(self
            .diff_changed_paths
            .get(&(from.to_string(), to.to_string()))
            .cloned()
            .unwrap_or_default())
    }

    fn changed_paths_in_commit(&self, commit: &str) -> Result<Vec<String>, GitError> {
        self.injected(GitMethod::ChangedPathsInCommit)?;
        Ok(self
            .changed_paths_in_commit
            .get(commit)
            .cloned()
            .unwrap_or_default())
    }

    fn is_gitignored(&self, path: &str) -> Result<bool, GitError> {
        self.injected(GitMethod::IsGitignored)?;
        if let Some(err) = self.is_gitignored_errors.get(path) {
            return Err(GitMethod::IsGitignored.error(err));
        }
        Ok(self.is_gitignored.get(path).copied().unwrap_or(false))
    }

    /// Answers as the per-path calls do, all or nothing: one unanswered path
    /// leaves the whole batch unanswered, as git refuses a whole batch.
    fn is_gitignored_each(&self, paths: &[String]) -> Result<Vec<bool>, GitError> {
        self.injected(GitMethod::IsGitignoredEach)?;
        paths.iter().map(|p| self.is_gitignored(p)).collect()
    }

    fn diff_added_lines(
        &self,
        from: &str,
        to: &str,
        path: &str,
    ) -> Result<Vec<(usize, String)>, GitError> {
        self.injected(GitMethod::DiffAddedLines)?;
        Ok(self
            .diff_added_lines
            .get(&(from.to_string(), to.to_string(), path.to_string()))
            .cloned()
            .unwrap_or_default())
    }

    fn diff_added_lines_in_commit(
        &self,
        commit: &str,
        path: &str,
    ) -> Result<Vec<(usize, String)>, GitError> {
        self.injected(GitMethod::DiffAddedLinesInCommit)?;
        Ok(self
            .diff_added_lines_in_commit
            .get(&(commit.to_string(), path.to_string()))
            .cloned()
            .unwrap_or_default())
    }

    fn added_lines_in_commit_superset(
        &self,
        commit: &str,
        paths: &[String],
    ) -> Result<Vec<(usize, String)>, GitError> {
        self.injected(GitMethod::AddedLinesInCommitSuperset)?;
        match self.added_lines_in_commit_superset.get(commit) {
            Some(answer) => answer
                .clone()
                .map_err(|e| GitMethod::AddedLinesInCommitSuperset.error(&e)),
            None => per_path_added_lines(self, commit, paths),
        }
    }

    fn file_lines_on(&self, reference: &str, path: &str) -> Result<Vec<(usize, String)>, GitError> {
        self.injected(GitMethod::FileLinesOn)?;
        Ok(self
            .file_lines_on
            .get(&(reference.to_string(), path.to_string()))
            .cloned()
            .unwrap_or_default())
    }

    fn path_tracked_on(&self, branch: &str, path: &str) -> Result<bool, GitError> {
        self.injected(GitMethod::PathTrackedOn)?;
        let key = (branch.to_string(), path.to_string());
        if let Some(err) = self.path_tracked_on_errors.get(&key) {
            return Err(GitMethod::PathTrackedOn.error(err));
        }
        Ok(self.path_tracked_on.get(&key).copied().unwrap_or(false))
    }

    fn is_ancestor(&self, commit: &str, branch: &str) -> Result<bool, GitError> {
        self.injected(GitMethod::IsAncestor)?;
        Ok(self
            .is_ancestor
            .get(&(commit.to_string(), branch.to_string()))
            .copied()
            .unwrap_or(false))
    }

    fn ls_files(&self) -> Result<TrackedFiles, EnumerationError> {
        self.ls_files_calls.fetch_add(1, Ordering::Relaxed);
        self.injected(GitMethod::LsFiles)
            .map_err(EnumerationError::Git)?;
        TrackedFiles::new(self.ls_files.clone())
    }

    fn last_commit_for_path(&self, path: &str) -> Result<Option<GitCommit>, GitError> {
        self.injected(GitMethod::LastCommitForPath)?;
        Ok(self.last_commit_for_path.get(path).cloned())
    }

    fn rename_target_for_path(&self, path: &str, sha: &str) -> Result<Option<String>, GitError> {
        self.injected(GitMethod::RenameTargetForPath)?;
        Ok(self
            .rename_target_for_path
            .get(&(path.to_string(), sha.to_string()))
            .cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EnumerationError, GitMethod, GitOps, MockGitOps, RealGitOps, TrackedFiles,
        parse_rename_target,
    };

    fn owned(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn an_empty_listing_is_not_a_tracked_tree() {
        assert_eq!(
            TrackedFiles::new(vec![]).err(),
            Some(EnumerationError::Empty)
        );
    }

    #[test]
    fn tracked_files_keep_the_listing_order_and_answer_membership() {
        let tracked = TrackedFiles::new(owned(&["b.rs", "a.rs"])).expect("non-empty listing");
        assert_eq!(tracked.paths(), owned(&["b.rs", "a.rs"]).as_slice());
        assert!(tracked.contains("a.rs"));
        assert!(!tracked.contains("c.rs"));
    }

    #[test]
    fn an_unseeded_mock_enumerates_nothing() {
        assert_eq!(
            MockGitOps::new().ls_files().err(),
            Some(EnumerationError::Empty)
        );
    }

    #[test]
    fn a_seeded_mock_enumerates_its_listing() {
        let mut git = MockGitOps::new();
        git.set_ls_files(owned(&["a.rs"]));
        let tracked = git.ls_files().expect("a seeded listing enumerates");
        assert_eq!(tracked.paths(), owned(&["a.rs"]).as_slice());
    }

    #[test]
    fn a_failed_mock_enumeration_is_a_git_error_even_when_seeded() {
        let mut git = MockGitOps::new();
        git.set_ls_files(owned(&["a.rs"]));
        git.fail(GitMethod::LsFiles);
        match git.ls_files() {
            Err(EnumerationError::Git(e)) => assert!(
                e.command.contains("ls-files"),
                "the GitError must name the command that failed, got {e:?}"
            ),
            other => panic!("expected Err(EnumerationError::Git(_)), got {other:?}"),
        }
    }

    #[test]
    fn a_failed_mock_question_is_a_git_error_even_when_seeded() {
        let mut git = MockGitOps::new();
        git.set_log_grep("main", "1", vec![]);
        git.set_is_gitignored("a.rs", true);
        git.set_path_tracked_on("main", "a.rs", true);
        for method in [
            GitMethod::LogGrep,
            GitMethod::IsGitignored,
            GitMethod::IsGitignoredEach,
            GitMethod::PathTrackedOn,
        ] {
            git.fail(method);
        }
        assert!(git.log_grep("main", "1").is_err());
        assert!(git.is_gitignored("a.rs").is_err());
        assert!(git.is_gitignored_each(&owned(&["a.rs"])).is_err());
        assert!(git.path_tracked_on("main", "a.rs").is_err());
    }

    #[test]
    fn every_remaining_failed_mock_question_is_a_git_error_even_when_seeded() {
        let mut git = MockGitOps::new();
        let lines = vec![(1, "x".to_string())];
        let commit = super::GitCommit {
            sha: "c".to_string(),
            subject: "s".to_string(),
        };
        git.set_diff_changed_paths("main", "c", owned(&["a.rs"]));
        git.set_changed_paths_in_commit("c", owned(&["a.rs"]));
        git.set_diff_added_lines("main", "c", "a.rs", lines.clone());
        git.set_diff_added_lines_in_commit("c", "a.rs", lines.clone());
        git.set_added_lines_in_commit_superset("c", Ok(lines.clone()));
        git.set_file_lines_on("main", "a.rs", lines);
        git.set_is_ancestor("c", "main", true);
        git.set_last_commit_for_path("a.rs", commit);
        git.set_rename_target_for_path("a.rs", "c", "b.rs");
        for method in [
            GitMethod::DiffChangedPaths,
            GitMethod::ChangedPathsInCommit,
            GitMethod::DiffAddedLines,
            GitMethod::DiffAddedLinesInCommit,
            GitMethod::AddedLinesInCommitSuperset,
            GitMethod::FileLinesOn,
            GitMethod::IsAncestor,
            GitMethod::LastCommitForPath,
            GitMethod::RenameTargetForPath,
        ] {
            git.fail(method);
        }
        assert!(git.diff_changed_paths("main", "c").is_err());
        assert!(git.changed_paths_in_commit("c").is_err());
        assert!(git.diff_added_lines("main", "c", "a.rs").is_err());
        assert!(git.diff_added_lines_in_commit("c", "a.rs").is_err());
        assert!(
            git.added_lines_in_commit_superset("c", &owned(&["a.rs"]))
                .is_err()
        );
        assert!(git.file_lines_on("main", "a.rs").is_err());
        assert!(git.is_ancestor("c", "main").is_err());
        assert!(git.last_commit_for_path("a.rs").is_err());
        assert!(git.rename_target_for_path("a.rs", "c").is_err());
    }

    #[test]
    fn unseeded_mock_questions_answer_nothing_rather_than_fail() {
        let git = MockGitOps::new();
        assert_eq!(git.diff_changed_paths("main", "c"), Ok(vec![]));
        assert_eq!(git.changed_paths_in_commit("c"), Ok(vec![]));
        assert_eq!(git.diff_added_lines("main", "c", "a.rs"), Ok(vec![]));
        assert_eq!(git.diff_added_lines_in_commit("c", "a.rs"), Ok(vec![]));
        assert_eq!(
            git.added_lines_in_commit_superset("c", &owned(&["a.rs"])),
            Ok(vec![])
        );
        assert_eq!(git.file_lines_on("main", "a.rs"), Ok(vec![]));
        assert_eq!(git.is_ancestor("c", "main"), Ok(false));
        assert_eq!(git.last_commit_for_path("a.rs"), Ok(None));
        assert_eq!(git.rename_target_for_path("a.rs", "c"), Ok(None));
    }

    #[test]
    fn a_failed_per_path_diff_fails_an_unseeded_superset() {
        let mut git = MockGitOps::new();
        git.set_diff_added_lines_in_commit("c", "a.rs", vec![(1, "x".to_string())]);
        git.fail(GitMethod::DiffAddedLinesInCommit);
        assert!(
            git.added_lines_in_commit_superset("c", &owned(&["a.rs"]))
                .is_err(),
            "the per-path union cannot answer for a per-path diff git did not give",
        );
    }

    #[test]
    fn a_failed_batch_leaves_the_per_path_question_answering() {
        let mut git = MockGitOps::new();
        git.set_is_gitignored("a.rs", true);
        git.fail(GitMethod::IsGitignoredEach);
        assert!(git.is_gitignored_each(&owned(&["a.rs"])).is_err());
        assert_eq!(git.is_gitignored("a.rs"), Ok(true));
    }

    /// A history snapshot must not cost `RealGitOps` its `Sync`: the CLI's
    /// one instance is shared by every detector.
    #[test]
    fn real_git_ops_with_a_history_snapshot_is_sync() {
        fn assert_sync<T: Sync>(_: &T) {}
        assert_sync(&RealGitOps::new("/nonexistent").with_history_snapshot("main"));
    }

    /// The measured single-rename shape: `git show -M --name-status --format=`
    /// prints `R<score>\t<old>\t<new>`.
    #[test]
    fn parse_rename_target_matches_measured_rename_line() {
        let stdout = "R100\told.rs\tsub/new.rs\n";
        assert_eq!(
            parse_rename_target(stdout, "old.rs"),
            Some("sub/new.rs".to_string()),
            "an R line whose old side matches must yield the new side",
        );
    }

    /// Modelled on 60be72d922, whose measured shape has the rename line NOT
    /// first (one unrelated `A` line precedes it), so the scan must not stop at
    /// the first non-`R` line. The preceding lines here are synthetic — the
    /// property under test is the position of the `R` line, not the exact
    /// neighbours that commit happens to carry.
    #[test]
    fn parse_rename_target_finds_rename_after_other_status_lines() {
        let stdout = "A\tcrates/reify-compiler/tests/harness_doc_chunks/mod.rs\n\
                      M\tcrates/reify-compiler/src/lib.rs\n\
                      R100\tcrates/reify-compiler/tests/geometry_chunk_smoke.rs\tcrates/reify-compiler/tests/harness_doc_chunks/geometry_chunk_smoke.rs\n";
        assert_eq!(
            parse_rename_target(stdout, "crates/reify-compiler/tests/geometry_chunk_smoke.rs"),
            Some(
                "crates/reify-compiler/tests/harness_doc_chunks/geometry_chunk_smoke.rs"
                    .to_string()
            ),
            "a rename line preceded by A/M lines must still be found",
        );
    }

    /// A genuine delete prints only `D\t<path>` lines — the fail-safe path that
    /// keeps `task-cites-deleted-path` unchanged.
    #[test]
    fn parse_rename_target_delete_only_output_is_none() {
        let stdout = "D\tdoomed.rs\nD\tcrates/other.rs\n";
        assert_eq!(
            parse_rename_target(stdout, "doomed.rs"),
            None,
            "a delete-only commit must not resolve a rename target",
        );
    }

    /// An `R` line for a DIFFERENT path must not match: the old side is the
    /// key, so the relation can never be inverted or cross-wired.
    #[test]
    fn parse_rename_target_other_path_rename_is_none() {
        let stdout = "R100\tunrelated.rs\tsub/unrelated.rs\n";
        assert_eq!(
            parse_rename_target(stdout, "old.rs"),
            None,
            "an R line whose old side is a different path must not match",
        );
        assert_eq!(
            parse_rename_target(stdout, "sub/unrelated.rs"),
            None,
            "querying the rename TARGET as if it were the source must not match",
        );
    }

    /// Empty stdout — the measured MERGE-commit shape (`git show` defaults to
    /// `--cc`, which prints no diff for a merge) and the empty-output case in
    /// general.
    #[test]
    fn parse_rename_target_empty_stdout_is_none() {
        assert_eq!(
            parse_rename_target("", "old.rs"),
            None,
            "empty stdout (e.g. a merge commit) must not resolve a rename target",
        );
    }
}
