//! [`MockGitOps`], the HashMap-backed [`GitOps`] tests answer git through,
//! and [`GitMethod`], which names a method a test makes fail. Compiled only
//! for tests and the `test-support` feature.

use super::{EnumerationError, GitCommit, GitError, GitOps, TrackedFiles};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

/// HashMap-backed [`GitOps`] for tests. Gated behind `feature = "test-support"`
/// so it never pollutes the production public API. The crate self-pulls this
/// feature in its own `[dev-dependencies]` so integration tests in
/// `tests/p5.rs` see it; downstream crates wanting to construct one for
/// their own tests should depend on `reify-audit` with the feature enabled.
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

/// The `+` lines of every [`GitOps::diff_added_lines_in_commit`] of `commit`
/// over `paths`, concatenated in order: the exact union, and so a valid answer
/// to [`GitOps::added_lines_in_commit_superset`]. `Err` when any per-path diff
/// went unanswered.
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
