//! The audit data model: what a detector is handed ([`AuditContext`], [`TaskMetadata`]) and what it emits ([`Finding`] with its [`Severity`], [`Pattern`] and [`EvidenceRef`]s).

use crate::git_ops::GitOps;
use crate::kind::{Kind, Layout, Locus, Pattern};
use crate::jcodemunch_ops::JCodemunchOps;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

// -----------------------------------------------------------------------
// Public surface — finding shape
// -----------------------------------------------------------------------

/// Severity ladder for findings emitted by any detector.
///
/// Per task description ("verified phantom-done → high"; the documented
/// false-positive guards "downgrade to low"). `Medium` is reserved for
/// metadata-cleanliness findings such as gitignored entries in
/// `metadata.files` (see
/// `~/.claude/projects/-home-leo-src-reify/memory/project_steward_metadata_files_gitignore_falsepositive.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Severity {
    Low,
    Medium,
    High,
}

/// A pointer to forensic evidence supporting a [`Finding`]. Renders verbatim
/// in the eventual `/audit` report; consumers may follow it back to the
/// underlying source (file, commit, metadata blob, runs.db row).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EvidenceRef {
    /// Filesystem path relative to `project_root`.
    File { path: String },
    /// One line of a file relative to `project_root`, and the `symbol` on it
    /// the finding is about — `None` when the finding is about the line
    /// itself. A detector that reports several findings per file carries
    /// each one's handle here, so a consumer (the `/audit` dedupe key, a
    /// follow-up title) reads it rather than parsing it out of the summary.
    FileLine {
        path: String,
        line: usize,
        symbol: Option<String>,
    },
    /// A git commit by SHA + first-line subject.
    Commit { sha: String, subject: String },
    /// One or more entries from a task's `metadata.files`.
    MetadataFiles { entries: Vec<String> },
    /// One row of a task's `metadata.delivered_checks`, located by its `name`
    /// — the handle a fixer needs to find the row — plus the `paths` pathspec
    /// the row asserts over.
    ///
    /// Deliberately NOT [`EvidenceRef::MetadataFiles`], whose doc above pins
    /// its meaning to "entries from a task's `metadata.files`": a
    /// delivered_check row is a different thing with a different repair, and
    /// collapsing the two would make the fixer guess which they were handed.
    DeliveredCheck { check_name: String, paths: Vec<String> },
    /// A row in `data/orchestrator/runs.db`. `key` is a free-form locator
    /// (e.g. `"task_id=3242"`) — humans, not parsers, consume this.
    RunsDb { table: String, key: String },
}

/// What a finding is about: a task, a file or directory, or the whole run.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Subject {
    /// A task, by id.
    Task(String),
    /// A file or directory, relative to `project_root`.
    Path(String),
    /// The whole run.
    Run,
}

impl Subject {
    /// The subject as one string: the task id, the path, or `""` for the run.
    pub fn key(&self) -> &str {
        match self {
            Subject::Task(key) | Subject::Path(key) => key,
            Subject::Run => "",
        }
    }

    /// The order findings about different subjects are listed in: paths
    /// first, lexically; then tasks, numeric ids by value and any other id
    /// after them, lexically; then the run.
    pub fn sort_key(&self) -> SubjectSortKey {
        SubjectSortKey(match self {
            Subject::Path(path) => SubjectRank::Path(path.clone()),
            Subject::Task(id) => SubjectRank::Task(match id.parse::<i64>() {
                Ok(number) => TaskIdRank::Numeric(number),
                Err(_) => TaskIdRank::Other(id.clone()),
            }),
            Subject::Run => SubjectRank::Run,
        })
    }
}

/// [`Subject::sort_key`]'s value; only its order is public.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SubjectSortKey(SubjectRank);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum SubjectRank {
    Path(String),
    Task(TaskIdRank),
    Run,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum TaskIdRank {
    Numeric(i64),
    Other(String),
}

/// A single forensic finding emitted by a detector: its [`Kind`], how severe
/// it is, what it is about ([`Subject`]), the detector's own words about it
/// (the detail), and the evidence it cites. Built only through the located
/// constructors, each of which asserts the kind's [`Locus`].
///
/// Serialises as its typed fields plus the ones derived from them (see
/// `FindingWire`), and deserialises only a record whose kind belongs to its
/// pattern, fits its subject, and agrees with every derived field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "FindingWire", try_from = "FindingWire")]
pub struct Finding {
    kind: Kind,
    severity: Severity,
    subject: Subject,
    detail: String,
    evidence: Vec<EvidenceRef>,
}

impl Finding {
    /// A finding about line `line` of `path`, and the `symbol` on it when the
    /// finding is about a symbol rather than the line. Its first evidence is
    /// that line.
    pub fn at_line(
        kind: Kind,
        severity: Severity,
        path: impl Into<String>,
        line: usize,
        symbol: Option<String>,
        detail: impl Into<String>,
    ) -> Finding {
        assert_locus(kind, Locus::Line);
        let path = path.into();
        let evidence = EvidenceRef::FileLine { path: path.clone(), line, symbol };
        Finding::new(kind, severity, Subject::Path(path), detail.into()).with_evidence(evidence)
    }

    /// A finding about the file or directory `path`. Its first evidence is
    /// that path.
    pub fn at_path(
        kind: Kind,
        severity: Severity,
        path: impl Into<String>,
        detail: impl Into<String>,
    ) -> Finding {
        assert_locus(kind, Locus::Path);
        let path = path.into();
        let evidence = EvidenceRef::File { path: path.clone() };
        Finding::new(kind, severity, Subject::Path(path), detail.into()).with_evidence(evidence)
    }

    /// A finding about the task `task_id`, with no evidence yet.
    pub fn for_task(
        kind: Kind,
        severity: Severity,
        task_id: impl Into<String>,
        detail: impl Into<String>,
    ) -> Finding {
        assert_locus(kind, Locus::Task);
        Finding::new(kind, severity, Subject::Task(task_id.into()), detail.into())
    }

    /// A finding about the whole run, with no evidence yet.
    pub fn run_level(kind: Kind, severity: Severity, detail: impl Into<String>) -> Finding {
        assert_locus(kind, Locus::Run);
        Finding::new(kind, severity, Subject::Run, detail.into())
    }

    /// The finding with `evidence` appended after what it already cites.
    pub fn with_evidence(mut self, evidence: EvidenceRef) -> Self {
        self.evidence.push(evidence);
        self
    }

    /// The finding with every entry of `evidence` appended, in order, after
    /// what it already cites.
    pub fn with_all_evidence(mut self, evidence: impl IntoIterator<Item = EvidenceRef>) -> Self {
        self.evidence.extend(evidence);
        self
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn pattern(&self) -> Pattern {
        self.kind.pattern()
    }

    pub fn severity(&self) -> Severity {
        self.severity
    }

    pub fn subject(&self) -> &Subject {
        &self.subject
    }

    /// The finding's subject as one string: see [`Subject::key`].
    pub fn subject_key(&self) -> &str {
        self.subject.key()
    }

    /// What the detector says about the subject, without the kind's token
    /// or the line.
    pub fn detail(&self) -> &str {
        &self.detail
    }

    pub fn evidence(&self) -> &[EvidenceRef] {
        &self.evidence
    }

    /// The line a line-located finding is about; `None` for a finding of any
    /// other locus, whatever lines its evidence cites.
    pub fn line(&self) -> Option<usize> {
        if self.kind.locus() != Locus::Line {
            return None;
        }
        match self.evidence.first() {
            Some(EvidenceRef::FileLine { line, .. }) => Some(*line),
            _ => None,
        }
    }

    /// The finding's one-line summary, laid out as its kind's [`Layout`]
    /// says.
    pub fn summary(&self) -> String {
        let (token, detail) = (self.kind.token(), &self.detail);
        match (self.kind.layout(), self.line()) {
            (Layout::Prefixed { line: true }, Some(line)) => {
                format!("{token}: line {line}: {detail}")
            }
            (Layout::Prefixed { .. }, _) => format!("{token}: {detail}"),
            (Layout::Bare, _) => detail.clone(),
        }
    }

    /// The finding's baseline fingerprint, `"{subject_key} :: {token} ::
    /// {detail}"`, with the detail's whitespace runs folded to one space and
    /// trimmed, so reflowing a marker's text leaves it unchanged.
    pub fn fingerprint(&self) -> String {
        let (subject, token) = (self.subject_key(), self.kind.token());
        format!("{subject} :: {token} :: {}", fold_whitespace(&self.detail))
    }

    /// The order findings are listed in: by pattern, then subject (see
    /// [`Subject::sort_key`]), then line. Findings on one line of one file
    /// tie, so a stable sort keeps them in the order they were emitted.
    pub fn sort_key(&self) -> SortKey {
        SortKey { pattern: self.pattern(), subject: self.subject.sort_key(), line: self.line() }
    }

    fn new(kind: Kind, severity: Severity, subject: Subject, detail: String) -> Finding {
        Finding { kind, severity, subject, detail, evidence: vec![] }
    }
}

/// [`Finding::sort_key`]'s value; only its order is public.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SortKey {
    pattern: Pattern,
    subject: SubjectSortKey,
    line: Option<usize>,
}

/// `s` with every run of ASCII whitespace folded to one space, and leading
/// and trailing whitespace dropped.
fn fold_whitespace(s: &str) -> String {
    s.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

/// The record a [`Finding`] is serialised as: its typed fields, with the kind
/// spelled as its token, beside the fields derived from them.
#[derive(Serialize, Deserialize)]
struct FindingWire {
    pattern: Pattern,
    kind: String,
    severity: Severity,
    subject: Subject,
    subject_key: String,
    /// Legacy mirror of `subject_key`, deleted by #8809 (PRD D5).
    task_id: String,
    summary: String,
    detail: String,
    evidence: Vec<EvidenceRef>,
}

impl From<Finding> for FindingWire {
    fn from(finding: Finding) -> FindingWire {
        FindingWire {
            pattern: finding.pattern(),
            kind: finding.kind.token().to_string(),
            severity: finding.severity,
            subject_key: finding.subject_key().to_string(),
            task_id: finding.subject_key().to_string(),
            summary: finding.summary(),
            subject: finding.subject,
            detail: finding.detail,
            evidence: finding.evidence,
        }
    }
}

impl TryFrom<FindingWire> for Finding {
    type Error = String;

    fn try_from(wire: FindingWire) -> Result<Finding, String> {
        let kind = wire_kind(wire.pattern, &wire.kind, &wire.subject, &wire.evidence)?;
        let finding = Finding {
            kind,
            severity: wire.severity,
            subject: wire.subject,
            detail: wire.detail,
            evidence: wire.evidence,
        };
        agrees("subject_key", &wire.subject_key, finding.subject_key())?;
        agrees("task_id", &wire.task_id, finding.subject_key())?;
        agrees("summary", &wire.summary, &finding.summary())?;
        Ok(finding)
    }
}

/// The kind a wire record names: the one of `pattern`'s kinds with `token`
/// whose locus is where `subject` and the first evidence place the finding.
fn wire_kind(
    pattern: Pattern,
    token: &str,
    subject: &Subject,
    evidence: &[EvidenceRef],
) -> Result<Kind, String> {
    let named: Vec<Kind> =
        Kind::all().filter(|kind| kind.pattern() == pattern && kind.token() == token).collect();
    if named.is_empty() {
        return Err(format!("pattern {pattern:?} has no kind {token:?}"));
    }
    let locus = wire_locus(subject, evidence);
    named.iter().copied().find(|kind| kind.locus() == locus).ok_or_else(|| {
        let loci: Vec<Locus> = named.iter().map(|kind| kind.locus()).collect();
        format!(
            "kind {token:?} of pattern {pattern:?} has locus {loci:?}, but the subject \
             {subject:?} places the finding at {locus:?}"
        )
    })
}

/// Where a finding's subject and first evidence place it: a path subject
/// whose first evidence is a line of that path is line-located.
fn wire_locus(subject: &Subject, evidence: &[EvidenceRef]) -> Locus {
    match subject {
        Subject::Task(_) => Locus::Task,
        Subject::Run => Locus::Run,
        Subject::Path(path) => match evidence.first() {
            Some(EvidenceRef::FileLine { path: line_path, .. }) if line_path == path => Locus::Line,
            _ => Locus::Path,
        },
    }
}

/// `Ok` iff a wire record's `field` holds the value its typed fields derive.
fn agrees(field: &str, wire: &str, derived: &str) -> Result<(), String> {
    if wire == derived {
        Ok(())
    } else {
        Err(format!("{field} is {wire:?}, but the finding's fields give {derived:?}"))
    }
}

/// The locus invariant: a finding is built only by the constructor of its
/// kind's own [`Locus`], in release builds too.
fn assert_locus(kind: Kind, expected: Locus) {
    let actual = kind.locus();
    assert!(
        actual == expected,
        "kind {kind:?} has locus {actual:?}, but this constructor builds a {expected:?} finding",
    );
}

// -----------------------------------------------------------------------
// Public surface — input shape
// -----------------------------------------------------------------------

/// The finding for a run in which a corpus-level detector's single
/// jcodemunch query failed, so it examined nothing: `kind` is that
/// detector's `*Unexamined` kind, `flag` its `--pattern` token, and `noun`
/// what its findings report. Low (exit-neutral), about the whole run, and
/// without evidence, since the failed query returned nothing to cite. Worded
/// so that the run's zero `noun` findings cannot be read as a clean result.
pub(crate) fn corpus_unexamined(
    kind: Kind,
    flag: &str,
    noun: &str,
    failure: &crate::JCodemunchCallFailed,
) -> Finding {
    Finding::run_level(
        kind,
        Severity::Low,
        format!(
            "{flag} examined nothing this run ({failure}); zero {noun} findings \
             are not a clean result — re-run once jcodemunch answers"
        ),
    )
}

/// Subset of Taskmaster's `tasks.json` schema needed by P5.
///
/// Caller pre-loads this from fused-memory / Taskmaster (T-4 CLI will be the
/// loader). Keeping the library decoupled from fused-memory's wire format
/// makes the API stable and mocking trivial — see
/// `f-infra-design.md` §3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMetadata {
    pub task_id: String,
    pub status: String,
    pub files: Vec<String>,
    pub done_provenance: Option<DoneProvenance>,
    /// The task's title from Taskmaster `tasks.json`. Used by P2 to downgrade
    /// to `Severity::Low` when the title itself signals a stub/placeholder.
    /// Populated by the T-4 CLI loader; defaulted to descriptive strings in tests.
    pub title: String,
    /// PRD path this task was decomposed from (`/prd`-decomposed tasks carry
    /// it; pre-`/prd` legacy tasks have `None`). P1 correlates a producer's
    /// `prd` against other tasks' `consumer_ref` to suppress orphan findings
    /// when a downstream consumer is queued. Per `f-infra-design.md` §5 P1.
    /// PPRDSTATUS groups a PRD's decomposition leaves by it. The wire keys the
    /// live loader reads it from: `fused_memory_client::source_prd`.
    pub prd: Option<String>,
    /// The producing PRD this task consumes (set on `/prd`-decomposed
    /// consumer tasks). P1's "downstream consumer task exists" guard matches
    /// a pending/in-progress task whose `consumer_ref` equals a producer's
    /// `prd`. `None` for legacy tasks. Per `f-infra-design.md` §5 P1.
    pub consumer_ref: Option<String>,
    /// `true` when the task is a foundation/scaffold task whose symbols are
    /// intentionally not yet consumed (`audit_foundation=true` metadata or a
    /// `## Phase N (foundation)` PRD header). P1 suppresses orphan findings
    /// for such tasks. Per `f-infra-design.md` §5 P1 false-positive guards.
    pub audit_foundation: Option<bool>,
    /// Epoch-seconds timestamp of the task's done-flip. P1's grace-window
    /// math compares `ctx.now() - done_at` against the 14-day window. `None`
    /// for non-`done` tasks (P1 skips them). The T-4 CLI converts the ISO
    /// timestamp once at the boundary. Per `f-infra-design.md` §5 P1.
    pub done_at: Option<i64>,
    /// Ids of the tasks this task depends on: the record's top-level `dependencies`.
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// `metadata.old_core_release` is truthy (Python `bool()`, the scheduler's reading).
    #[serde(default)]
    pub has_old_core_release: bool,
    /// `metadata.deferred_watch` is truthy (Python `bool()`, the scheduler's reading).
    #[serde(default)]
    pub has_deferred_watch: bool,
    /// `metadata.trigger_met` is truthy (Python `bool()`, the scheduler's reading).
    #[serde(default)]
    pub trigger_met: bool,
}

/// `metadata.done_provenance` payload as written by reify-orchestrator's
/// resolution path. `kind` is one of `"merged"`, `"found_on_main"`,
/// `"manual"`, etc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoneProvenance {
    pub kind: Option<String>,
    pub commit: Option<String>,
    pub note: Option<String>,
}

/// Read-only execution context threaded into each detector's `check(...)`.
///
/// Borrowed from caller (D-1 hook path or periodic `/audit` sweep) so the
/// crate never owns a connection or spawns processes itself. Built only
/// through [`AuditContext::new`] and its builders.
pub struct AuditContext<'a> {
    project_root: PathBuf,
    conn: &'a rusqlite::Connection,
    git: &'a dyn GitOps,
    jcodemunch: &'a dyn JCodemunchOps,
    task_metadata: HashMap<String, TaskMetadata>,
    target_task_id: Option<String>,
    now: i64,
}

impl<'a> AuditContext<'a> {
    /// A context over `project_root` with no tasks, no target, and the run
    /// clock read from the system clock now.
    pub fn new(
        project_root: impl Into<PathBuf>,
        conn: &'a rusqlite::Connection,
        git: &'a dyn GitOps,
        jcodemunch: &'a dyn JCodemunchOps,
    ) -> Self {
        AuditContext {
            project_root: project_root.into(),
            conn,
            git,
            jcodemunch,
            task_metadata: HashMap::new(),
            target_task_id: None,
            now: system_clock_epoch_seconds(),
        }
    }

    /// The task corpus the detectors examine.
    pub fn with_tasks(mut self, task_metadata: HashMap<String, TaskMetadata>) -> Self {
        self.task_metadata = task_metadata;
        self
    }

    /// Restricts the sweep entry points to the single task `task_id`.
    pub fn targeting(mut self, task_id: impl Into<String>) -> Self {
        self.target_task_id = Some(task_id.into());
        self
    }

    // G-allow: test-support synthetic clock for deterministic grace-window tests; production uses the clock read at construction
    pub fn at_time(mut self, epoch_seconds: i64) -> Self {
        self.now = epoch_seconds;
        self
    }

    pub fn project_root(&self) -> &Path {
        &self.project_root
    }

    pub fn conn(&self) -> &'a rusqlite::Connection {
        self.conn
    }

    pub fn git(&self) -> &'a dyn GitOps {
        self.git
    }

    /// Source-introspection seam for P1 (changed-symbol / reference queries).
    /// Required and object-safe, mirroring [`git`](Self::git): production
    /// supplies a real jcodemunch-MCP-backed impl; tests use
    /// [`MockJCodemunchOps`](crate::MockJCodemunchOps). Per `f-infra-design.md` §3 (pure-logic) and §5
    /// P1 (source-introspection behind a mockable seam).
    pub fn jcodemunch(&self) -> &'a dyn JCodemunchOps {
        self.jcodemunch
    }

    pub fn task_metadata(&self) -> &HashMap<String, TaskMetadata> {
        &self.task_metadata
    }

    /// When `Some`, the periodic-sweep [`p5_phantom_done::check`](crate::p5_phantom_done::check) entry point
    /// restricts its work to that single task. Honored by periodic-sweep
    /// callers; intentionally ignored by [`p5_phantom_done::check_pre_done`](crate::p5_phantom_done::check_pre_done),
    /// which takes `task_id` as an explicit argument for O(1) HashMap lookup
    /// on the D-1 hot path (setting both would be confusing and the explicit
    /// parameter is unambiguous).
    pub fn target_task_id(&self) -> Option<&str> {
        self.target_task_id.as_deref()
    }

    /// The run clock in epoch seconds, for P1's grace-window math: read once
    /// at construction, or fixed by [`at_time`](Self::at_time) so tests get
    /// deterministic grace-window boundaries. Epoch-seconds keeps the crate's
    /// dep-set minimal (no chrono/time) per `f-infra-design.md` §12.
    pub fn now(&self) -> i64 {
        self.now
    }

    /// Contents of tracked file `path` (root-relative), or `None` when it
    /// cannot be read.
    ///
    /// The tracked-file read for PTODO, PDSSENTINEL, PDOCCOVER and PDIAG. Only
    /// ENUMERATION is a git seam — those detectors take path membership from
    /// the listing the dispatcher hands them and then read the working tree
    /// directly through here, so a path that is tracked but absent,
    /// unreadable, a directory, or not valid UTF-8 is SKIPPED fail-safe: no
    /// finding, no panic. That matters because the callers are scanners run
    /// over the whole repo, where one unreadable file must not be able to take
    /// the detector — or the verify gate it runs in — down.
    pub(crate) fn read_relative(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.project_root.join(path)).ok()
    }
}

fn system_clock_epoch_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is after UNIX_EPOCH")
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    /// Every arm of the tracked-file read that PTODO, PDSSENTINEL and
    /// PDOCCOVER each used to inline separately and none of them tested
    /// directly: the path resolves against `project_root` rather than the
    /// process cwd, and anything unreadable — absent, a directory, or not
    /// valid UTF-8 — yields `None` rather than a finding or a panic.
    ///
    /// The encoding arm is the one a real corpus reaches: `read_to_string`
    /// fails on invalid UTF-8, so any tracked file with a swept extension and
    /// binary-ish content exercises it, and it is what the detectors'
    /// `files_scanned` accounting means when it excludes paths whose read
    /// yielded `None`.
    #[test]
    fn read_relative_resolves_against_project_root_and_skips_unreadable() {
        use super::AuditContext;
        use crate::git_ops::MockGitOps;
        use crate::jcodemunch_ops::MockJCodemunchOps;
        use rusqlite::Connection;

        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(root.path().join("crates/x/src")).expect("mkdir src");
        std::fs::write(root.path().join("crates/x/src/a.rs"), "fn a() {}\n").expect("write");
        std::fs::create_dir_all(root.path().join("crates/x/tests")).expect("mkdir tests");

        let conn = Connection::open_in_memory().expect("in-memory db");
        let git = MockGitOps::new();
        let jc = MockJCodemunchOps::new();
        let ctx = AuditContext::new(root.path().to_path_buf(), &conn, &git, &jc);

        assert_eq!(
            ctx.read_relative("crates/x/src/a.rs").as_deref(),
            Some("fn a() {}\n"),
            "the path is resolved against project_root, not the process cwd",
        );
        assert_eq!(
            ctx.read_relative("crates/x/src/absent.rs"),
            None,
            "an absent file is skipped fail-safe",
        );
        assert_eq!(
            ctx.read_relative("crates/x/tests"),
            None,
            "a directory is unreadable — `None`, never a panic",
        );

        std::fs::write(root.path().join("crates/x/src/bad.rs"), [0xFF, 0xFE, 0x00])
            .expect("write non-UTF-8");
        assert_eq!(
            ctx.read_relative("crates/x/src/bad.rs"),
            None,
            "a non-UTF-8 file is skipped fail-safe, not a panic",
        );
    }

    fn epoch_seconds_now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the epoch")
            .as_secs() as i64
    }

    #[test]
    fn new_starts_with_no_tasks_no_target_and_the_construction_time_clock() {
        use super::AuditContext;
        use crate::git_ops::MockGitOps;
        use crate::jcodemunch_ops::MockJCodemunchOps;
        use rusqlite::Connection;
        use std::path::Path;

        let conn = Connection::open_in_memory().expect("in-memory db");
        let git = MockGitOps::new();
        let jc = MockJCodemunchOps::new();

        let before = epoch_seconds_now();
        let ctx = AuditContext::new("/tmp/fake-project", &conn, &git, &jc);
        let after = epoch_seconds_now();

        assert_eq!(ctx.project_root(), Path::new("/tmp/fake-project"));
        assert!(
            ctx.task_metadata().is_empty(),
            "a new context holds no tasks"
        );
        assert_eq!(ctx.target_task_id(), None, "a new context targets no task");
        assert!(
            before <= ctx.now() && ctx.now() <= after,
            "the clock is read at construction: {before} <= {} <= {after}",
            ctx.now(),
        );
    }

    #[test]
    fn builders_set_the_corpus_the_target_and_the_clock() {
        use super::{AuditContext, TaskMetadata};
        use crate::git_ops::MockGitOps;
        use crate::jcodemunch_ops::MockJCodemunchOps;
        use rusqlite::Connection;
        use std::collections::HashMap;

        let conn = Connection::open_in_memory().expect("in-memory db");
        let git = MockGitOps::new();
        let jc = MockJCodemunchOps::new();
        let task = TaskMetadata {
            task_id: "7".to_string(),
            status: "done".to_string(),
            files: vec![],
            done_provenance: None,
            title: "a task".to_string(),
            prd: None,
            consumer_ref: None,
            audit_foundation: None,
            done_at: None,
            dependencies: vec![],
            has_old_core_release: false,
            has_deferred_watch: false,
            trigger_met: false,
        };

        let ctx = AuditContext::new("/tmp/fake-project", &conn, &git, &jc)
            .with_tasks(HashMap::from([("7".to_string(), task)]))
            .targeting("7")
            .at_time(1_700_000_000);

        let keys: Vec<&str> = ctx.task_metadata().keys().map(String::as_str).collect();
        assert_eq!(keys, ["7"], "with_tasks installs exactly the given corpus");
        assert_eq!(ctx.target_task_id(), Some("7"));
        assert_eq!(ctx.now(), 1_700_000_000);
    }

    /// A subject's key is the string the legacy `task_id` field carried.
    #[test]
    fn subject_key_is_the_legacy_task_id_string() {
        use super::Subject;

        assert_eq!(Subject::Task("8612".to_string()).key(), "8612");
        assert_eq!(Subject::Path("crates/x/src/a.rs".to_string()).key(), "crates/x/src/a.rs");
        assert_eq!(Subject::Run.key(), "");
    }

    /// Task ids order numerically, with a non-numeric id after every numeric
    /// one and non-numerics lexically among themselves; paths order
    /// lexically; and the forms rank Path, then Task, then Run.
    #[test]
    fn subject_sort_key_orders_ids_numerically_paths_lexically_and_forms_path_task_run() {
        use super::Subject;

        let task = |id: &str| Subject::Task(id.to_string());
        let path = |p: &str| Subject::Path(p.to_string());
        let mut subjects = vec![
            Subject::Run,
            task("abd"),
            task("10"),
            path("crates/b.rs"),
            task("8612"),
            task("abc"),
            task("9"),
            path("crates/a.rs"),
        ];
        subjects.sort_by_key(|subject| subject.sort_key());
        assert_eq!(
            subjects,
            vec![
                path("crates/a.rs"),
                path("crates/b.rs"),
                task("9"),
                task("10"),
                task("8612"),
                task("abc"),
                task("abd"),
                Subject::Run,
            ],
        );
    }

    #[test]
    fn subject_serialises_externally_tagged_lowercase_and_round_trips() {
        use super::Subject;
        use serde_json::json;

        let cases = [
            (Subject::Task("8612".to_string()), json!({"task": "8612"})),
            (Subject::Path("crates/x/src/a.rs".to_string()), json!({"path": "crates/x/src/a.rs"})),
            (Subject::Run, json!("run")),
        ];
        for (subject, wire) in cases {
            assert_eq!(serde_json::to_value(&subject).expect("serialise"), wire);
            let back: Subject = serde_json::from_value(wire).expect("deserialise");
            assert_eq!(back, subject);
        }
    }

    /// The located constructors: how each renders its summary, which
    /// evidence it puts first, what the accessors read back, and the locus
    /// invariant every constructor asserts.
    mod located {
        use crate::kind::{Kind, PdiagKind, PprdStatusKind, PtodoKind, UnexaminedScope};
        use crate::model::{EvidenceRef, Finding, Severity, Subject};

        fn file_line(path: &str, line: usize, symbol: Option<&str>) -> EvidenceRef {
            EvidenceRef::FileLine {
                path: path.to_string(),
                line,
                symbol: symbol.map(str::to_string),
            }
        }

        fn file(path: &str) -> EvidenceRef {
            EvidenceRef::File { path: path.to_string() }
        }

        fn untracked_at_line_12() -> Finding {
            Finding::at_line(
                Kind::PTodo(PtodoKind::Untracked),
                Severity::High,
                "a.rs",
                12,
                None,
                "   // TODO: x",
            )
        }

        fn ratchet_at_path() -> Finding {
            Finding::at_path(
                Kind::PDiag(PdiagKind::Ratchet),
                Severity::High,
                "crates/x/src/a.rs",
                "crates/x/src/a.rs has 2 code-less site(s)",
            )
        }

        fn phantom_done_for_task_7() -> Finding {
            Finding::for_task(
                Kind::P5PhantomDone,
                Severity::High,
                "7",
                "metadata.status=done but no provenance",
            )
        }

        fn task_unexamined_run_level() -> Finding {
            Finding::run_level(
                Kind::P1TaskUnexamined(UnexaminedScope::Run),
                Severity::Low,
                "P1 ran without jcodemunch this run",
            )
        }

        #[test]
        fn a_prefixed_line_kind_renders_token_line_and_detail() {
            assert_eq!(untracked_at_line_12().summary(), "untracked: line 12:    // TODO: x");
        }

        #[test]
        fn a_prefixed_kind_without_line_renders_token_and_detail_only() {
            let f = Finding::at_line(
                Kind::PPrdStatus(PprdStatusKind::CiteStatusContradiction),
                Severity::High,
                "docs/p.md",
                4,
                None,
                "docs/p.md line 4: #1 is asserted …",
            );
            assert_eq!(f.summary(), "cite-status-contradiction: docs/p.md line 4: #1 is asserted …");
        }

        #[test]
        fn a_bare_kind_renders_the_detail_verbatim() {
            assert_eq!(phantom_done_for_task_7().summary(), "metadata.status=done but no provenance");
        }

        #[test]
        fn a_run_level_kind_renders_token_and_detail() {
            assert_eq!(
                task_unexamined_run_level().summary(),
                "task-unexamined: P1 ran without jcodemunch this run",
            );
        }

        #[test]
        fn at_line_puts_the_file_line_first() {
            assert_eq!(untracked_at_line_12().evidence(), [file_line("a.rs", 12, None)]);
            let with_symbol = Finding::at_line(
                Kind::PDeadCode,
                Severity::Low,
                "crates/x/src/a.rs",
                3,
                Some("helper".to_string()),
                "dead",
            );
            assert_eq!(with_symbol.evidence(), [file_line("crates/x/src/a.rs", 3, Some("helper"))]);
        }

        #[test]
        fn at_path_puts_the_file_first() {
            assert_eq!(ratchet_at_path().evidence(), [file("crates/x/src/a.rs")]);
        }

        #[test]
        fn for_task_and_run_level_add_no_evidence() {
            assert_eq!(phantom_done_for_task_7().evidence(), []);
            assert_eq!(task_unexamined_run_level().evidence(), []);
        }

        #[test]
        fn with_evidence_appends_in_order() {
            let a = file("a.rs");
            let b = EvidenceRef::RunsDb { table: "runs".to_string(), key: "task_id=7".to_string() };
            let task = phantom_done_for_task_7().with_evidence(a.clone()).with_evidence(b.clone());
            assert_eq!(task.evidence(), [a.clone(), b.clone()]);
            let line = untracked_at_line_12().with_evidence(a.clone());
            assert_eq!(line.evidence(), [file_line("a.rs", 12, None), a]);
        }

        #[test]
        fn with_all_evidence_appends_every_entry_in_order() {
            let a = file("a.rs");
            let b = EvidenceRef::RunsDb {
                table: "runs".to_string(),
                key: "task_id=7".to_string(),
            };
            let task = phantom_done_for_task_7().with_all_evidence([a.clone(), b.clone()]);
            assert_eq!(task.evidence(), [a.clone(), b.clone()]);
            let line = untracked_at_line_12().with_all_evidence(vec![a.clone(), b.clone()]);
            assert_eq!(line.evidence(), [file_line("a.rs", 12, None), a, b]);
        }

        #[test]
        fn line_reads_the_file_line_and_is_none_elsewhere() {
            assert_eq!(untracked_at_line_12().line(), Some(12));
            assert_eq!(ratchet_at_path().line(), None);
            assert_eq!(phantom_done_for_task_7().line(), None);
            assert_eq!(task_unexamined_run_level().line(), None);

            let task_citing_a_line = Finding::for_task(
                Kind::P1TaskUnexamined(UnexaminedScope::Task),
                Severity::Low,
                "7",
                "skipped",
            )
            .with_evidence(file_line("crates/x/src/a.rs", 4, Some("helper")));
            assert_eq!(task_citing_a_line.line(), None);
        }

        #[test]
        fn pattern_and_severity_are_what_was_given() {
            let f = untracked_at_line_12();
            assert_eq!(f.pattern(), Kind::PTodo(PtodoKind::Untracked).pattern());
            assert_eq!(f.severity(), Severity::High);
            let g = task_unexamined_run_level();
            assert_eq!(g.pattern(), Kind::P1TaskUnexamined(UnexaminedScope::Run).pattern());
            assert_eq!(g.severity(), Severity::Low);
        }

        #[test]
        fn kind_is_what_was_given() {
            assert_eq!(untracked_at_line_12().kind(), Kind::PTodo(PtodoKind::Untracked));
            assert_eq!(ratchet_at_path().kind(), Kind::PDiag(PdiagKind::Ratchet));
            assert_eq!(phantom_done_for_task_7().kind(), Kind::P5PhantomDone);
            assert_eq!(
                task_unexamined_run_level().kind(),
                Kind::P1TaskUnexamined(UnexaminedScope::Run),
            );
        }

        #[test]
        fn subject_is_the_path_the_task_or_the_run() {
            assert_eq!(untracked_at_line_12().subject(), &Subject::Path("a.rs".to_string()));
            assert_eq!(
                ratchet_at_path().subject(),
                &Subject::Path("crates/x/src/a.rs".to_string()),
            );
            assert_eq!(phantom_done_for_task_7().subject(), &Subject::Task("7".to_string()));
            assert_eq!(task_unexamined_run_level().subject(), &Subject::Run);
        }

        /// The detail is what the constructor was given: no token, no
        /// `line N: `.
        #[test]
        fn detail_is_the_given_text_without_token_or_line() {
            assert_eq!(untracked_at_line_12().detail(), "   // TODO: x");
            assert_eq!(ratchet_at_path().detail(), "crates/x/src/a.rs has 2 code-less site(s)");
            assert_eq!(
                phantom_done_for_task_7().detail(),
                "metadata.status=done but no provenance",
            );
            assert_eq!(task_unexamined_run_level().detail(), "P1 ran without jcodemunch this run");

            let g_allow = Finding::at_line(
                Kind::PTodo(PtodoKind::GAllowOrphaned),
                Severity::High,
                "crates/x/src/a.rs",
                9,
                None,
                "#1 status=done: // G-allow: x",
            );
            assert_eq!(g_allow.detail(), "#1 status=done: // G-allow: x");
            assert!(!g_allow.detail().contains("line 9"), "got {:?}", g_allow.detail());
            assert!(!g_allow.detail().contains("g-allow-orphaned"), "got {:?}", g_allow.detail());
            assert_eq!(g_allow.summary(), "g-allow-orphaned: line 9: #1 status=done: // G-allow: x");
        }

        /// `subject_key()` is the string the legacy `task_id` carried.
        #[test]
        fn subject_key_is_the_path_the_task_id_or_empty() {
            assert_eq!(untracked_at_line_12().subject_key(), "a.rs");
            assert_eq!(ratchet_at_path().subject_key(), "crates/x/src/a.rs");
            assert_eq!(phantom_done_for_task_7().subject_key(), "7");
            assert_eq!(task_unexamined_run_level().subject_key(), "");
        }

        #[test]
        #[should_panic(expected = "kind PTodo(Untracked) has locus Line, but this constructor builds a Path finding")]
        fn at_path_refuses_a_line_kind() {
            Finding::at_path(Kind::PTodo(PtodoKind::Untracked), Severity::High, "a.rs", "x");
        }

        #[test]
        #[should_panic(expected = "kind P5PhantomDone has locus Task, but this constructor builds a Line finding")]
        fn at_line_refuses_a_task_kind() {
            Finding::at_line(Kind::P5PhantomDone, Severity::High, "a.rs", 1, None, "x");
        }

        #[test]
        #[should_panic(expected = "kind PDiag(Ratchet) has locus Path, but this constructor builds a Task finding")]
        fn for_task_refuses_a_path_kind() {
            Finding::for_task(Kind::PDiag(PdiagKind::Ratchet), Severity::High, "7", "x");
        }

        #[test]
        #[should_panic(expected = "kind P1TaskUnexamined(Task) has locus Task, but this constructor builds a Run finding")]
        fn run_level_refuses_a_task_scope_unexamined_kind() {
            Finding::run_level(Kind::P1TaskUnexamined(UnexaminedScope::Task), Severity::Low, "x");
        }
    }

    /// `fingerprint()` is `"{subject_key} :: {token} :: {detail}"` with the
    /// detail's whitespace folded, read from the fields. Each case keeps the
    /// expected string the summary-parsing `ptodo::fingerprint` pinned.
    mod fingerprint {
        use crate::kind::{Kind, PtodoKind};
        use crate::model::{Finding, Severity};

        fn ptodo_at_line(kind: PtodoKind, path: &str, line: usize, detail: &str) -> Finding {
            Finding::at_line(Kind::PTodo(kind), Severity::Medium, path, line, None, detail)
        }

        #[test]
        fn a_structural_finding_drops_the_line_and_folds_whitespace() {
            let finding =
                ptodo_at_line(PtodoKind::Untracked, "crates/foo/bar.rs", 12, "   // TODO: wire   this");
            assert_eq!(finding.fingerprint(), "crates/foo/bar.rs :: untracked :: // TODO: wire this");
        }

        #[test]
        fn a_malformed_cite_folds_like_any_structural_finding() {
            let finding = ptodo_at_line(
                PtodoKind::MalformedCite,
                "crates/reify-eval/src/dispatcher.rs",
                5,
                "// TODO(task-3445): some  text",
            );
            assert_eq!(
                finding.fingerprint(),
                "crates/reify-eval/src/dispatcher.rs :: malformed-cite :: // TODO(task-3445): some text",
            );
        }

        #[test]
        fn an_orphaned_cite_keeps_its_id_and_status() {
            let finding = ptodo_at_line(
                PtodoKind::Orphaned,
                "crates/reify-eval/src/engine_purposes.rs",
                7,
                "#4551 status=done: // FIXME(#4551): x",
            );
            assert_eq!(
                finding.fingerprint(),
                "crates/reify-eval/src/engine_purposes.rs :: orphaned :: #4551 status=done: // FIXME(#4551): x",
            );
        }

        #[test]
        fn an_unknown_id_keeps_its_id() {
            let finding = ptodo_at_line(
                PtodoKind::UnknownId,
                "crates/reify-solver/src/lib.rs",
                99,
                "#9999: // TODO(#9999): placeholder",
            );
            assert_eq!(
                finding.fingerprint(),
                "crates/reify-solver/src/lib.rs :: unknown-id :: #9999: // TODO(#9999): placeholder",
            );
        }

        #[test]
        fn a_phantom_tracking_claim_folds_whitespace() {
            let finding = ptodo_at_line(
                PtodoKind::PhantomTracking,
                "crates/reify-core/src/primitives.rs",
                59,
                "// work   tracked separately",
            );
            assert_eq!(
                finding.fingerprint(),
                "crates/reify-core/src/primitives.rs :: phantom-tracking :: // work tracked separately",
            );
        }

        #[test]
        fn a_bare_ignore_is_its_attribute() {
            let finding =
                ptodo_at_line(PtodoKind::BareIgnore, "crates/reify-eval/tests/connect_eval.rs", 12, "#[ignore]");
            assert_eq!(
                finding.fingerprint(),
                "crates/reify-eval/tests/connect_eval.rs :: bare-ignore :: #[ignore]",
            );
        }

        #[test]
        fn a_parked_anchor_keeps_its_status_and_flag() {
            let finding = ptodo_at_line(
                PtodoKind::ParkedOnAnchor,
                "crates/foo/bar.rs",
                7,
                "#42 status=deferred (do_not_complete): // TODO(#42): perf",
            );
            assert_eq!(
                finding.fingerprint(),
                "crates/foo/bar.rs :: parked-on-anchor :: #42 status=deferred (do_not_complete): // TODO(#42): perf",
            );
        }

        #[test]
        fn an_inverse_lane_finding_is_keyed_by_its_task_id() {
            let finding = Finding::for_task(
                Kind::PTodo(PtodoKind::TaskCitesDeletedPath),
                Severity::Medium,
                "4592",
                "task #4592   cites deleted path 'a.rs' (last touched abc)",
            );
            assert_eq!(
                finding.fingerprint(),
                "4592 :: task-cites-deleted-path :: task #4592 cites deleted path 'a.rs' (last touched abc)",
            );
        }

        /// A bare kind's summary carries no token, but its fingerprint does:
        /// the token is read from the kind, not parsed out of the summary.
        #[test]
        fn a_bare_kind_is_fingerprinted_with_its_token() {
            let finding = Finding::for_task(
                Kind::P5PhantomDone,
                Severity::Medium,
                "7",
                "weird summary with no colon",
            );
            assert_eq!(finding.fingerprint(), "7 :: phantom-done :: weird summary with no colon");
        }

        #[test]
        fn every_internal_whitespace_run_folds_to_one_space() {
            let finding = ptodo_at_line(PtodoKind::Untracked, "a.rs", 1, "a\t\n  b   c");
            assert_eq!(finding.fingerprint(), "a.rs :: untracked :: a b c");
        }

        #[test]
        fn leading_and_trailing_whitespace_is_trimmed() {
            for detail in ["   abc", "abc   ", "  abc  "] {
                let finding = ptodo_at_line(PtodoKind::Untracked, "a.rs", 1, detail);
                assert_eq!(finding.fingerprint(), "a.rs :: untracked :: abc", "detail {detail:?}");
            }
        }

        #[test]
        fn an_all_whitespace_detail_leaves_an_empty_text_field() {
            for detail in ["    ", "\t\n ", ""] {
                let finding = ptodo_at_line(PtodoKind::Untracked, "a.rs", 1, detail);
                assert_eq!(finding.fingerprint(), "a.rs :: untracked :: ", "detail {detail:?}");
            }
        }
    }

    /// `sort_key()` orders findings by pattern, then subject, then line.
    mod sort_key {
        use crate::kind::{Kind, Pattern, PtodoKind, UnexaminedScope};
        use crate::model::{Finding, Severity};

        fn ptodo_at_line(kind: PtodoKind, path: &str, line: usize) -> Finding {
            Finding::at_line(Kind::PTodo(kind), Severity::Medium, path, line, None, "x")
        }

        fn phantom_done(task_id: &str) -> Finding {
            Finding::for_task(Kind::P5PhantomDone, Severity::High, task_id, "x")
        }

        #[test]
        fn findings_sort_by_pattern_then_subject_then_line() {
            let mut findings = [
                ptodo_at_line(PtodoKind::Orphaned, "b.rs", 1),
                ptodo_at_line(PtodoKind::Untracked, "a.rs", 10),
                Finding::run_level(Kind::P1TaskUnexamined(UnexaminedScope::Run), Severity::Low, "x"),
                ptodo_at_line(PtodoKind::GAllowOrphaned, "a.rs", 9),
                phantom_done("10"),
                Finding::for_task(Kind::P1TaskUnexamined(UnexaminedScope::Task), Severity::Low, "3", "x"),
                phantom_done("9"),
            ];
            findings.sort_by_key(Finding::sort_key);

            let order: Vec<(Pattern, &str, Option<usize>)> =
                findings.iter().map(|f| (f.pattern(), f.subject_key(), f.line())).collect();
            assert_eq!(
                order,
                [
                    (Pattern::P5PhantomDone, "9", None),
                    (Pattern::P5PhantomDone, "10", None),
                    (Pattern::P1TaskUnexamined, "3", None),
                    (Pattern::P1TaskUnexamined, "", None),
                    (Pattern::PTodo, "a.rs", Some(9)),
                    (Pattern::PTodo, "a.rs", Some(10)),
                    (Pattern::PTodo, "b.rs", Some(1)),
                ],
            );
        }

        /// Several findings on one line of one file tie, so a stable sort
        /// keeps them in the order the detector emitted them.
        #[test]
        fn findings_on_one_line_tie_whatever_their_kind_or_detail() {
            let orphaned = Finding::at_line(
                Kind::PTodo(PtodoKind::Orphaned),
                Severity::High,
                "a.rs",
                4,
                None,
                "#9 status=done: x",
            );
            let unknown = Finding::at_line(
                Kind::PTodo(PtodoKind::UnknownId),
                Severity::Medium,
                "a.rs",
                4,
                None,
                "#10: x",
            );
            assert_eq!(orphaned.sort_key(), unknown.sort_key());
        }
    }

    /// The JSON a finding serialises to carries its typed fields beside the
    /// legacy ones, and deserialising it checks the typed fields agree.
    mod wire {
        use crate::kind::{Kind, Pattern, PdiagKind, PtodoKind, UnexaminedScope};
        use crate::model::{EvidenceRef, Finding, Severity};
        use serde_json::{Value, json};
        use std::collections::BTreeSet;

        fn g_allow_at_line_9() -> Finding {
            Finding::at_line(
                Kind::PTodo(PtodoKind::GAllowOrphaned),
                Severity::High,
                "a.rs",
                9,
                None,
                "#1 status=done: // G-allow: x",
            )
        }

        fn ratchet_at_path() -> Finding {
            Finding::at_path(
                Kind::PDiag(PdiagKind::Ratchet),
                Severity::High,
                "crates/x/src/a.rs",
                "crates/x/src/a.rs has 2 code-less site(s)",
            )
        }

        fn phantom_done_for_task_8612() -> Finding {
            Finding::for_task(Kind::P5PhantomDone, Severity::High, "8612", "no provenance")
                .with_evidence(EvidenceRef::MetadataFiles { entries: vec!["a.rs".to_string()] })
        }

        fn task_unexamined_run_level() -> Finding {
            Finding::run_level(
                Kind::P1TaskUnexamined(UnexaminedScope::Run),
                Severity::Low,
                "P1 ran without jcodemunch this run",
            )
        }

        fn one_of_every_locus() -> [Finding; 4] {
            [g_allow_at_line_9(), ratchet_at_path(), phantom_done_for_task_8612(), task_unexamined_run_level()]
        }

        fn to_value(finding: &Finding) -> Value {
            serde_json::to_value(finding).expect("serialise")
        }

        fn rejection(value: Value) -> String {
            match serde_json::from_value::<Finding>(value) {
                Ok(finding) => panic!("accepted {finding:?}"),
                Err(e) => e.to_string().to_lowercase(),
            }
        }

        #[test]
        fn a_finding_serialises_its_typed_and_legacy_keys() {
            let value = to_value(&g_allow_at_line_9());
            let keys: BTreeSet<&str> = value.as_object().expect("an object").keys().map(String::as_str).collect();
            let expected = [
                "pattern", "kind", "severity", "subject", "subject_key", "task_id", "summary", "detail",
                "evidence",
            ];
            assert_eq!(keys, BTreeSet::from(expected));
        }

        #[test]
        fn the_kind_is_its_token_the_summary_rendered_and_the_detail_raw() {
            let value = to_value(&g_allow_at_line_9());
            assert_eq!(value["pattern"], "PTodo");
            assert_eq!(value["kind"], "g-allow-orphaned");
            assert_eq!(value["summary"], "g-allow-orphaned: line 9: #1 status=done: // G-allow: x");
            assert_eq!(value["detail"], "#1 status=done: // G-allow: x");
        }

        #[test]
        fn the_subject_is_a_tagged_path_or_task_or_the_bare_run() {
            assert_eq!(to_value(&ratchet_at_path())["subject"], json!({"path": "crates/x/src/a.rs"}));
            assert_eq!(to_value(&phantom_done_for_task_8612())["subject"], json!({"task": "8612"}));
            assert_eq!(to_value(&task_unexamined_run_level())["subject"], json!("run"));
        }

        #[test]
        fn subject_key_and_the_legacy_task_id_are_the_subjects_key() {
            for finding in one_of_every_locus() {
                let value = to_value(&finding);
                assert_eq!(value["subject_key"], finding.subject().key(), "{value}");
                assert_eq!(value["task_id"], finding.subject().key(), "{value}");
            }
        }

        #[test]
        fn a_finding_of_every_locus_round_trips() {
            for finding in one_of_every_locus() {
                let back: Finding = serde_json::from_value(to_value(&finding)).expect("deserialise");
                assert_eq!(back, finding);
            }
        }

        /// The dispatcher's record of a detector that examined nothing is a
        /// run-level kind of the detector's own pattern, and the wire reads it
        /// back.
        #[test]
        fn an_unexamined_detector_round_trips_as_a_run_level_finding() {
            let finding = Finding::run_level(
                Kind::Unexamined { pattern: Pattern::PManifestCite },
                Severity::High,
                "PCITE examined nothing this run: git ls-files failed: not a git repository",
            );
            let value = to_value(&finding);
            assert_eq!(value["kind"], "unexamined");
            assert_eq!(value["pattern"], "PManifestCite");
            assert_eq!(value["subject"], json!("run"));
            assert!(
                value["summary"].as_str().is_some_and(|s| s.starts_with("unexamined: ")),
                "{value}"
            );
            let back: Finding = serde_json::from_value(value).expect("deserialise");
            assert_eq!(back, finding);
        }

        /// A pattern whose own kinds record an unexamined detector is never
        /// dispatched, so nothing can record it unexamined and the wire
        /// refuses the claim.
        #[test]
        fn an_unexamined_record_pattern_has_no_dispatcher_unexamined_kind() {
            let mut value = to_value(&Finding::run_level(
                Kind::Unexamined {
                    pattern: Pattern::PManifestCite,
                },
                Severity::High,
                "PCITE examined nothing this run",
            ));
            value["pattern"] = json!("PDeadCodeUnexamined");
            let error = rejection(value);
            assert!(
                error.contains("pdeadcodeunexamined")
                    && error.contains("has no kind \"unexamined\""),
                "{error}"
            );
        }

        #[test]
        fn a_kind_token_outside_its_pattern_is_rejected_naming_both() {
            let mut value = to_value(&ratchet_at_path());
            value["kind"] = json!("untracked");
            let error = rejection(value);
            assert!(error.contains("pdiag") && error.contains("untracked"), "{error}");
        }

        #[test]
        fn a_subject_contradicting_the_kinds_locus_is_rejected_naming_both() {
            let mut value = to_value(&g_allow_at_line_9());
            value["subject"] = json!("run");
            let error = rejection(value);
            assert!(error.contains("g-allow-orphaned") && error.contains("run"), "{error}");
            assert!(
                error.contains("but the subject run places the finding at run"),
                "{error}"
            );
        }

        #[test]
        fn a_derived_field_disagreeing_with_the_fields_is_rejected_naming_both() {
            for (key, stale) in [("summary", "untracked: x"), ("subject_key", "b.rs"), ("task_id", "b.rs")] {
                let mut value = to_value(&g_allow_at_line_9());
                value[key] = json!(stale);
                let error = rejection(value);
                assert!(error.contains(key) && error.contains(stale), "{key}: {error}");
            }
        }
    }

    /// The nine-field record `tests/common/task_json.rs` and
    /// `scripts/smoke-predone-hook.sh` write into a `--tasks-file` still
    /// parses: the hold facts default to "no edges, nothing set".
    #[test]
    fn a_nine_field_tasks_file_record_defaults_the_hold_facts() {
        use super::TaskMetadata;

        let record = serde_json::json!({
            "task_id": "7",
            "status": "pending",
            "files": ["crates/reify-audit/src/lib.rs"],
            "done_provenance": null,
            "title": "Task 7",
            "prd": null,
            "consumer_ref": null,
            "audit_foundation": null,
            "done_at": null
        });
        let task: TaskMetadata =
            serde_json::from_value(record).expect("a nine-field record deserializes");
        assert!(task.dependencies.is_empty());
        assert!(!task.has_old_core_release);
        assert!(!task.has_deferred_watch);
        assert!(!task.trigger_met);
    }
}
