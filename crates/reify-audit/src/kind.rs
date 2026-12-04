//! The finding taxonomy: which detector [`Pattern`] a finding belongs to,
//! and which [`Kind`] of finding it is within that pattern.
//!
//! A [`Kind`]'s token is the stable prefix of the finding's summary, its
//! [`Locus`] says what the finding is about (a line, a path, a task or the
//! whole run), and its [`Layout`] says how the summary is rendered from the
//! token and the finding's detail. Severity is not a property of a kind: each
//! detector decides it, often from facts about the run.

use serde::{Deserialize, Serialize};

/// Declares a fieldless enum together with its `ALL` list from ONE variant
/// list, so a variant cannot exist without being in `ALL`.
macro_rules! enum_with_all {
    (
        $(#[$enum_meta:meta])*
        $vis:vis enum $name:ident { $($(#[$variant_meta:meta])* $variant:ident,)+ }
    ) => {
        $(#[$enum_meta])*
        $vis enum $name { $($(#[$variant_meta])* $variant,)+ }

        impl $name {
            /// Every variant, in declaration order.
            $vis const ALL: &'static [$name] = &[$($name::$variant),+];
        }
    };
}
pub(crate) use enum_with_all;

/// Declares one detector's finding kinds with their summary tokens from ONE
/// list: the enum, its `ALL`, and `token()`.
macro_rules! token_kinds {
    (
        $(#[$enum_meta:meta])*
        pub enum $name:ident { $($(#[$variant_meta:meta])* $variant:ident => $token:literal,)+ }
    ) => {
        enum_with_all! {
            $(#[$enum_meta])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            pub enum $name { $($(#[$variant_meta])* $variant,)+ }
        }

        impl $name {
            /// The kind's token: the prefix of its findings' summaries.
            pub const fn token(self) -> &'static str {
                match self { $($name::$variant => $token,)+ }
            }
        }
    };
}

enum_with_all! {
    /// Detector pattern identifier. Each variant identifies one detector pattern;
    /// downstream consumers (T-4 CLI report renderer) dispatch on this field alone
    /// for severity routing.
    ///
    /// - `P5PhantomDone` — phantom-done: commit provenance cannot be corroborated.
    /// - `P2ConsumerStub` — consumer task with stub markers in changed lines.
    /// - `P1ProducerOrphan` — producer with no non-test workspace callers.
    /// - `P1TaskUnexamined` / `P5LivePathUnexamined` — P1 / P5 H2 left
    ///   unexamined something it should have examined. Per-task form: that
    ///   task's `get_changed_symbols` query failed, or `find_references` failed
    ///   for some of its symbols. Run-level form, subject `Subject::Run`: the run had no
    ///   usable jcodemunch seam from the start.
    /// - `PDeadCodeUnexamined` / `PUntestedUnexamined` /
    ///   `PLayerViolationUnexamined` — PDEAD / PUNTESTED / PLAYER examined
    ///   nothing this run because its single jcodemunch query failed after a
    ///   successful handshake. A seam unavailable from the start of the run
    ///   records none of them: that construction layer is separate, and those
    ///   detectors then report zero findings with no such record.
    /// - `P5MetadataFilesGitignored` — metadata-hygiene: gitignored paths in
    ///   `metadata.files` that should be stripped. Complement to `P5PhantomDone`
    ///   (medium-severity cleanliness signal, not a phantom-done).
    ///   See `project_steward_metadata_files_gitignore_falsepositive.md`.
    ///
    /// ## Naming convention
    ///
    /// All variants carry a `P<N>` prefix mapping to the corresponding
    /// `f-infra-design.md` §5 invariant. New detector variants must follow the
    /// same `P<N><Name>` shape so downstream dispatch (T-4 CLI report renderer)
    /// can route on prefix without an out-of-band mapping table.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    pub enum Pattern {
        /// P5 — phantom-done: a task marked `status=done` whose claimed
        /// provenance commit cannot be corroborated against runs.db /
        /// `git log main`.
        P5PhantomDone,
        /// P2 — consumer-with-stub: added lines in `metadata.files` contain
        /// canonical stub markers (TODO(pending), unimplemented!, etc.).
        /// See `docs/architecture-audit/f-infra-design.md` §5 P2.
        P2ConsumerStub,
        /// P1 — producer-orphan: a `done` task introduced a public symbol that
        /// has no non-test caller in the workspace and no pending/in-progress
        /// consumer task; flagged Medium past the 14-day grace window, Low
        /// within it. See `docs/architecture-audit/f-infra-design.md` §5 P1.
        P1ProducerOrphan,
        /// P1 — task-unexamined: P1 left unexamined something it should have
        /// examined. Two forms, told apart by the finding's subject alone:
        ///
        /// - **per-task** (`Subject::Task`), at most one per task, for
        ///   either of two failed calls (see
        ///   [`JCodemunchCallFailed`](crate::JCodemunchCallFailed)): the task's
        ///   `get_changed_symbols` query failed, so none of it was examined; or
        ///   `find_references` failed for one or more of its symbols, which are
        ///   named in the summary and cited as [`EvidenceRef::FileLine`](crate::EvidenceRef::FileLine)
        ///   evidence, while its other symbols were examined as usual;
        /// - **run-level** (`Subject::Run`, the convention the corpus-level
        ///   detectors use): the run had no usable jcodemunch seam from the start
        ///   — unreachable, handshake refused, or an unusable index — so P1
        ///   examined no task. At most one per run; the summary names the reason
        ///   ([`jcodemunch_seam::SeamUnavailable`](crate::jcodemunch_seam::SeamUnavailable)).
        ///
        /// Always Low, so it never moves the exit code. Its presence is what
        /// stops such a sweep from reading as clean: without it, zero
        /// producer-orphan findings would be indistinguishable from a range that
        /// introduced nothing.
        P1TaskUnexamined,
        /// Metadata-hygiene: one or more entries in `metadata.files` are
        /// gitignored paths that should be stripped. Distinct from `P5PhantomDone`
        /// (medium-severity cleanliness signal, not a phantom-done).
        P5MetadataFilesGitignored,
        /// P-dead-code — public symbol with no callers above a minimum confidence
        /// threshold, as reported by `mcp__jcodemunch__get_dead_code_v2`.
        /// See `docs/prds/reify-audit-p1-jcodemunch-substrate.md` §3.
        PDeadCode,
        /// P-dead-code-unexamined: PDEAD's one `get_dead_code_v2` query failed
        /// after a successful handshake, so PDEAD examined nothing this run.
        /// Always Low (exit-neutral), subject `Subject::Run`, at most one per run; its
        /// presence stops zero [`Pattern::PDeadCode`] findings reading as clean.
        PDeadCodeUnexamined,
        /// P-untested — symbol not reached by any test above a minimum confidence
        /// threshold, as reported by `mcp__jcodemunch__get_untested_symbols`.
        /// See `docs/prds/reify-audit-p1-jcodemunch-substrate.md` §3.
        PUntested,
        /// P-untested-unexamined: PUNTESTED's one `get_untested_symbols` query
        /// failed after a successful handshake, so PUNTESTED examined nothing
        /// this run. Always Low (exit-neutral), subject `Subject::Run`, at most one per
        /// run; its presence stops zero [`Pattern::PUntested`] findings reading
        /// as clean.
        PUntestedUnexamined,
        /// P-layer-violation — an import that violates the project's layer rules,
        /// as reported by `mcp__jcodemunch__get_layer_violations`.
        /// See `docs/prds/reify-audit-p1-jcodemunch-substrate.md` §3.
        PLayerViolation,
        /// P-layer-violation-unexamined: PLAYER's one `get_layer_violations`
        /// query failed after a successful handshake, so PLAYER examined nothing
        /// this run. Always Low (exit-neutral), subject `Subject::Run`, at most one per
        /// run; its presence stops zero [`Pattern::PLayerViolation`] findings
        /// reading as clean.
        PLayerViolationUnexamined,
        /// P5 — tests-assert-empty: a `done` task whose added test function BOTH
        /// (a) carries a placeholder/empty/not_yet/notyet/stub/todo/unimplemented
        /// marker in its fn name AND (b) asserts an empty/vacuous result
        /// (`is_empty()`, `vec![]`, `Vec::new()`, `assert_eq!(.., 0)`,
        /// `assert_eq!(.., [])`). The double-gate suppresses legitimately-empty
        /// capability tests while flagging placeholder tests that mask a missing
        /// implementation. See task 4140 / esc-4137-196 and
        /// `docs/architecture-audit/f-infra-design.md` §5 P5.
        P5TestsAssertEmpty,
        /// P5 — live-path-stranded: a `done` task whose changed capability symbol
        /// has no non-test workspace caller (stranded by a live-path relocation).
        /// Requires cross-crate scope (metadata.files span ≥2 distinct
        /// `crates/<name>/` roots) to scope to the documented cross-crate relocation
        /// pattern and avoid duplicating P1's single-crate orphan domain.
        /// Reuses P1's per-symbol suppression guards (stdlib scope-exclude,
        /// `#[allow(dead_code)]`, `#[cfg(test)]`, non-blank `// G-allow:`).
        /// See task 4140 / esc-4137-196 and
        /// `docs/architecture-audit/f-infra-design.md` §5 P5.
        P5LivePathStranded,
        /// P5 — live-path-unexamined: H2 left unexamined something it should
        /// have examined. H2's counterpart of [`Pattern::P1TaskUnexamined`], with
        /// the same two forms told apart by the finding's subject:
        ///
        /// - **per-task**: a cross-crate `done` task whose `get_changed_symbols`
        ///   query failed, or for some of whose symbols `find_references` failed
        ///   (named and cited as for P1). At most one per task;
        /// - **run-level** (`Subject::Run`): the run had no usable jcodemunch
        ///   seam from the start, and it sweeps at least one task H2 would have
        ///   queried for. At most one per run.
        ///
        /// Always Low, so it never moves the exit code; its presence stops zero
        /// `P5LivePathStranded` findings from reading as clean.
        P5LivePathUnexamined,
        /// PTODO — TODO-tracking-invariant: a TODO-family marker that is not backed
        /// by a *live* canonical `#NNNN` task citation. The §8.3 finding `kind` is
        /// a [`PtodoKind`] under [`Kind::PTodo`], rendered as the summary's stable
        /// prefix, rather than a per-kind variant here. Three lanes emit under
        /// this one variant, all Medium severity:
        /// - **Structural lane (task α)** — a marker with no canonical cite at all:
        ///   `untracked` / `malformed-cite` / `phantom-tracking` / `bare-ignore`.
        /// - **Liveness lane (task β)** — a canonical cite resolved against
        ///   `.taskmaster/tasks/tasks.db`: `orphaned` (cited status is terminal —
        ///   done / cancelled — summary carries the id + status) or `unknown-id`
        ///   (the cite parses but the id is absent from the DB).
        /// - **Inverse lane (task ζ)** — for each non-terminal task in the master
        ///   task DB, each `metadata.files` path absent from the tracked-file set
        ///   is checked for git history. If history exists, the last-touching
        ///   commit decides between two kinds: it RENAMED the path to a target
        ///   still tracked at HEAD → `task-cites-renamed-path` (summary carries
        ///   the task id, both paths, and the commit sha); otherwise the path was
        ///   deleted → `task-cites-deleted-path` (summary carries the task id,
        ///   path, and last commit sha). Paths that never existed (presumed
        ///   to-be-created) pass.
        ///
        /// The liveness and inverse lanes degrade fail-soft together (§6.7): when
        /// the task DB is missing or unreadable both are skipped with a single stderr
        /// breadcrumb and the structural lane still runs in full (exit class unchanged).
        /// See `docs/prds/reify-audit-ptodo-detector.md` §8 (grammar) / §6.3
        /// (inverse lane) / §6.7 (degradation).
        ///
        /// As of task ε (#4557) this pattern participates in the no-`--pattern`
        /// default sweep at Medium severity (exit-neutral: exit code = High count).
        PTodo,
        /// PDSSENTINEL — ds-sentinel reintroduction guard: a `dimensionless_scalar()`
        /// call that follows, within a bounded backward line window, a
        /// `diagnostics.push(Diagnostic::error(... UnresolvedType ...))` push in
        /// the scoped compiler source files, and is NOT marked with a
        /// `// ds-sentinel:allow <reason>` escape comment.
        ///
        /// Advisory / Medium severity — the same posture as PTODO/malformed-cite.
        /// Joins the no-`--pattern` default `/audit` sweep via `is_none_or`
        /// (mirroring `run_ptodo`). Structural: reads the working tree via
        /// `ls_files()` + `std::fs`, never contacts jcodemunch.
        ///
        /// Scope: `crates/reify-compiler/src/{entity,functions,traits,expr}.rs` and
        /// `crates/reify-compiler/src/conformance/*.rs` (PRD §8 scope).
        ///
        /// Reference: `docs/prds/dimensionless-scalar-sentinel-stampout.md` §8/§10.
        PDsSentinel,
        /// PDIAG — codes-mandatory ratchet (`INV-SF-6 diagnostics-carry-codes`):
        /// a `Diagnostic::error(...)` / `Diagnostic::warning(...)` construction
        /// site in scoped Rust source with no `.with_code(...)` attached within a
        /// bounded forward line window, and not marked with a `// pdiag:allow —
        /// reason` escape. The escape is forward-scoped and bounded by the next
        /// constructor as well as by the window, so one escape covers exactly one
        /// site and can never reach backwards over the site above it. Per-file
        /// counts ratchet against the committed
        /// `crates/reify-audit/pdiag-baseline.txt` manifest.
        ///
        /// **High** severity for a count that exceeds its baseline row (or a file
        /// with sites and no row) — unlike PTODO/PDSSENTINEL this pattern DOES
        /// move the process exit code, which is the hard gate PRD §8 boundary
        /// row 8 requires. Under-count and orphan-row advisories are Medium and
        /// exit-neutral, so an opportunistic fix never turns a diff RED. OPT-IN
        /// via `is_some_and` (mirroring `run_pdead`), NOT a member of the
        /// no-`--pattern` default sweep: because its verdicts move the exit code,
        /// joining that sweep would make every consumer which omits `--pattern`
        /// go RED the moment this ratchet drifted. Structural: reads the working
        /// tree via `ls_files()` + `std::fs`, never contacts jcodemunch or the
        /// task DB.
        ///
        /// Scope: `crates/<name>/src/**.rs` + `gui/src-tauri/src/**.rs`, minus the
        /// detector's own crate, `reify-test-support`, `tests/`-segment paths and
        /// `#[cfg(test)]` bodies.
        ///
        /// Reference: `docs/prds/v0_6/eradicate-silent-undef.md` §3 Leg C / §7;
        /// remediation: `docs/notes/diagnostic-severity-policy.md` §3.
        PDiag,
        /// PDOCCOVER — bidirectional registry↔chunk name drift between the
        /// compiler's builtin-name registries and the MCP language-reference
        /// chunks (`crates/reify-mcp/src/tools/chunks/*.md`). ONE detector, two
        /// directions, its finding categories carried as a stable summary prefix
        /// (PTODO's `kind`-as-prefix convention above), all at
        /// [`Severity::High`](crate::Severity::High):
        ///
        /// - **Omission lane** — a `*_NAMES` registry entry in
        ///   `crates/reify-compiler/src/units.rs` that is not documented in any
        ///   chunk, not marked `// pdoccover:allow — <reason>`, and not ledgered
        ///   as a bare-name row → `undocumented-name:`. Ratchet-honesty sibling:
        ///   `stale-allow-entry:` (an allow-marked name that IS documented).
        /// - **Fabrication lane** — a call-shaped name documented in a chunk that
        ///   exists nowhere in the compiler/stdlib sources and is not ledgered as
        ///   a `<chunk path>:<name>` row → `fabricated-name:`.
        /// - Both lanes share `allow-missing-reason:` — a `pdoccover:allow` token
        ///   with a blank reason body confers NO exemption and is itself a finding.
        /// - `stale-baseline-entry:` — a row of the committed ledger
        ///   `crates/reify-audit/pdoccover-baseline.txt` that settles no live debt.
        /// - `census-empty:` / `no-chunks:` — no registry name, or no readable
        ///   chunk (a failed `git ls-files` is both): the run's ONLY finding, so a
        ///   tree PDOCCOVER never read cannot report clean.
        ///
        /// **Opt-in only**, like PDIAG: the exit code is the High-severity count,
        /// so a drifting ledger in the no-`--pattern` default sweep would move
        /// every bare `reify-audit` exit code. The hard gate over the committed
        /// ledger is `tests/infra/test_reify_audit_pdoccover.sh`. Structural:
        /// reads the working tree via `ls_files()` + `std::fs`, never contacts
        /// jcodemunch.
        ///
        /// Reference: `docs/prds/v0_6/doc-chunk-truth-enforcement.md` §(b) / leaf γ.
        PDocCover,
        /// PDCHECK — `delivered_checks` dead-path lane: a non-terminal task's
        /// `kind: grep` capability-check row whose pathspec no longer resolves
        /// against the tracked-file set. TWO finding kinds, carried as a stable
        /// summary prefix (PTODO's `kind`-as-prefix convention above) and split on
        /// the row's `expect` polarity, because both readings of the runner's rc=1
        /// on an empty pathspec are silent but they are opposite defects:
        ///
        /// - `delivered-check-unsatisfiable-path` (**High**) — `expect: present`
        ///   and every path in the row absent. rc=1 reads as FAILED, so every
        ///   dependent blocks forever at `DEP_CAPABILITY_NOT_DELIVERED`.
        /// - `delivered-check-vacuous-absent-path` (**Medium**) — `expect: absent`
        ///   and every path absent. The identical rc=1 reads as PASSED, so the
        ///   check succeeds while asserting nothing.
        ///
        /// Quantified over the WHOLE row: a multi-`paths` row runs as ONE
        /// `git grep -E -e <pattern> <ref> -- <paths...>`, an ANY-match, so one
        /// dead path among live ones leaves the row satisfiable and yields no
        /// finding. Rename-vs-delete changes only the repair hint and is carried as
        /// [`EvidenceRef`](crate::EvidenceRef), not as a third and fourth kind.
        ///
        /// **Opt-in only** (`is_some_and`, mirroring PDIAG/PDOCCOVER): the High
        /// kind moves the process exit code, which is the High-severity count.
        /// Reads `ls_files()` plus a read-only `.taskmaster/tasks/tasks.db`; never
        /// contacts jcodemunch.
        ///
        /// Reference: `docs/architecture-audit/f-infra-design.md` §5.
        PDeliveredCheckPath,
        /// PCITE — capability-manifest cite lane: a symbol a
        /// `docs/prds/**/*.capability-manifest.md` row cites as `grep:` evidence
        /// that no tracked source outside `docs/` and markdown contains. Two kinds,
        /// carried as a stable summary prefix (PTODO's `kind`-as-prefix convention
        /// above): `fabricated-cite:` (one per manifest and name) and
        /// `allow-missing-reason:` (a `pcite:allow` marker with no reason body,
        /// which exempts nothing). Each carries one [`EvidenceRef::FileLine`](crate::EvidenceRef::FileLine):
        /// the manifest line, and the cited symbol for `fabricated-cite:`.
        ///
        /// **Medium only** — report-only and exit-neutral, so the lane cannot gate
        /// even when selected. Opt-in, like PDIAG/PDOCCOVER/PDCHECK. Structural:
        /// reads the working tree via `ls_files()` + `std::fs`, never contacts
        /// jcodemunch. Grammar, oracle and their measured basis: `pcite.rs`.
        PManifestCite,
        /// PPRDSTATUS — PRD status-prose drift. The [`pprdstatus`](crate::pprdstatus) module doc is
        /// the canonical definition of its lanes, inputs and opt-in rationale.
        PPrdStatus,
        /// PLINECITE — stale hard line cites. The [`plinecite`](crate::plinecite) module doc is the
        /// canonical definition.
        PLineCite,
        /// POLDCORE — the old-core hold. The [`poldcore`](crate::poldcore) module doc is the
        /// canonical definition.
        POldCoreHold,
    }
}

/// What a finding is about, which fixes the subject and the primary evidence
/// its constructor gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Locus {
    /// One line of a file: subject the path, first evidence the line.
    Line,
    /// A whole file or directory: subject the path, first evidence the path.
    Path,
    /// A task: subject the task id.
    Task,
    /// The whole run: no subject.
    Run,
}

/// How a finding's summary is rendered from its kind's token and its detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layout {
    /// `"{token}: {detail}"`, or `"{token}: line {n}: {detail}"` when `line`.
    Prefixed { line: bool },
    /// The detail alone.
    Bare,
}

enum_with_all! {
    /// Which of its two forms an unexamined finding takes: one task left
    /// unexamined, or a run that examined no task at all.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum UnexaminedScope {
        Task,
        Run,
    }
}

token_kinds! {
    /// PTODO's kinds: four structural, three liveness, two G-allow and two
    /// inverse-lane.
    pub enum PtodoKind {
        Untracked => "untracked",
        MalformedCite => "malformed-cite",
        PhantomTracking => "phantom-tracking",
        BareIgnore => "bare-ignore",
        Orphaned => "orphaned",
        ParkedOnAnchor => "parked-on-anchor",
        UnknownId => "unknown-id",
        GAllowOrphaned => "g-allow-orphaned",
        GAllowUnknownId => "g-allow-unknown-id",
        TaskCitesDeletedPath => "task-cites-deleted-path",
        TaskCitesRenamedPath => "task-cites-renamed-path",
    }
}

impl PtodoKind {
    /// Whether the kind is one of the G-allow lane's, which resolves the owner
    /// cites of `// G-allow:` lines rather than source markers.
    pub const fn is_g_allow(self) -> bool {
        matches!(self, PtodoKind::GAllowOrphaned | PtodoKind::GAllowUnknownId)
    }
}

token_kinds! {
    /// PDIAG's kinds.
    pub enum PdiagKind {
        Ratchet => "pdiag-ratchet",
        BaselineStale => "pdiag-baseline-stale",
        BaselineUnreadable => "pdiag-baseline-unreadable",
        CensusEmpty => "pdiag-census-empty",
    }
}

token_kinds! {
    /// PDOCCOVER's kinds.
    pub enum PdocCoverKind {
        UndocumentedName => "undocumented-name",
        StaleAllowEntry => "stale-allow-entry",
        FabricatedName => "fabricated-name",
        AllowMissingReason => "allow-missing-reason",
        StaleBaselineEntry => "stale-baseline-entry",
        CensusEmpty => "census-empty",
        NoChunks => "no-chunks",
    }
}

token_kinds! {
    /// PDCHECK's kinds.
    pub enum PdeliveredCheckKind {
        UnsatisfiablePath => "delivered-check-unsatisfiable-path",
        VacuousAbsentPath => "delivered-check-vacuous-absent-path",
    }
}

token_kinds! {
    /// PCITE's kinds.
    pub enum PciteKind {
        FabricatedCite => "fabricated-cite",
        AllowMissingReason => "allow-missing-reason",
    }
}

token_kinds! {
    /// PPRDSTATUS's kinds.
    pub enum PprdStatusKind {
        StaleStatusHeader => "stale-status-header",
        CiteStatusContradiction => "cite-status-contradiction",
    }
}

token_kinds! {
    /// PLINECITE's kinds.
    pub enum PlineCiteKind {
        LineCite => "line-cite",
        AllowMissingReason => "allow-missing-reason",
        StaleBaselineEntry => "stale-baseline-entry",
        ScopeEmpty => "scope-empty",
    }
}

token_kinds! {
    /// POLDCORE's kinds.
    pub enum PoldCoreKind {
        HoldMissed => "hold-missed",
        HoldMissedRegistrationOnly => "hold-missed-registration-only",
        HolderState => "holder-state",
        HoldListInvalid => "hold-list-invalid",
    }
}

/// The kind of a finding: one variant per [`Pattern`], carrying the
/// detector's own kind where a pattern has several, plus
/// [`Kind::Unexamined`], the one variant every pattern shares except those
/// whose own kinds already record an unexamined detector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    P5PhantomDone,
    P2ConsumerStub,
    P1ProducerOrphan,
    P1TaskUnexamined(UnexaminedScope),
    P5MetadataFilesGitignored,
    PDeadCode,
    PDeadCodeUnexamined,
    PUntested,
    PUntestedUnexamined,
    PLayerViolation,
    PLayerViolationUnexamined,
    P5TestsAssertEmpty,
    P5LivePathStranded,
    P5LivePathUnexamined(UnexaminedScope),
    PTodo(PtodoKind),
    PDsSentinel,
    PDiag(PdiagKind),
    PDocCover(PdocCoverKind),
    PDeliveredCheckPath(PdeliveredCheckKind),
    PManifestCite(PciteKind),
    PPrdStatus(PprdStatusKind),
    PLineCite(PlineCiteKind),
    POldCoreHold(PoldCoreKind),
    /// The dispatcher could not run this pattern's detector (e.g. a failed
    /// tree enumeration); the detail names the cause. Never of a pattern
    /// whose kinds already [record an unexamined detector](Kind::records_unexamined).
    Unexamined { pattern: Pattern },
}

impl Kind {
    /// Every kind, grouped by pattern in [`Pattern::ALL`] order.
    pub fn all() -> impl Iterator<Item = Kind> {
        Pattern::ALL
            .iter()
            .flat_map(|&pattern| Kind::of_pattern(pattern))
    }

    /// The kinds of `pattern`: its detector's, then [`Kind::Unexamined`]
    /// unless those kinds are themselves records of an unexamined detector,
    /// which nothing dispatches and so nothing can leave unexamined.
    /// Exhaustive over [`Pattern`], so a new pattern cannot be left out of
    /// [`Kind::all`].
    fn of_pattern(pattern: Pattern) -> Vec<Kind> {
        let mut kinds = Kind::of_detector(pattern);
        if !kinds.iter().any(|kind| kind.records_unexamined()) {
            kinds.push(Kind::Unexamined { pattern });
        }
        kinds
    }

    /// Whether a finding of this kind records that a detector examined
    /// nothing, rather than something it found.
    const fn records_unexamined(self) -> bool {
        match self {
            Kind::P1TaskUnexamined(_)
            | Kind::P5LivePathUnexamined(_)
            | Kind::PDeadCodeUnexamined
            | Kind::PUntestedUnexamined
            | Kind::PLayerViolationUnexamined
            | Kind::Unexamined { .. } => true,
            Kind::P5PhantomDone
            | Kind::P2ConsumerStub
            | Kind::P1ProducerOrphan
            | Kind::P5MetadataFilesGitignored
            | Kind::PDeadCode
            | Kind::PUntested
            | Kind::PLayerViolation
            | Kind::P5TestsAssertEmpty
            | Kind::P5LivePathStranded
            | Kind::PTodo(_)
            | Kind::PDsSentinel
            | Kind::PDiag(_)
            | Kind::PDocCover(_)
            | Kind::PDeliveredCheckPath(_)
            | Kind::PManifestCite(_)
            | Kind::PPrdStatus(_)
            | Kind::PLineCite(_)
            | Kind::POldCoreHold(_) => false,
        }
    }

    /// The kinds `pattern`'s detector emits.
    fn of_detector(pattern: Pattern) -> Vec<Kind> {
        fn each<T: Copy>(all: &[T], wrap: fn(T) -> Kind) -> Vec<Kind> {
            all.iter().copied().map(wrap).collect()
        }
        match pattern {
            Pattern::P5PhantomDone => vec![Kind::P5PhantomDone],
            Pattern::P2ConsumerStub => vec![Kind::P2ConsumerStub],
            Pattern::P1ProducerOrphan => vec![Kind::P1ProducerOrphan],
            Pattern::P1TaskUnexamined => each(UnexaminedScope::ALL, Kind::P1TaskUnexamined),
            Pattern::P5MetadataFilesGitignored => vec![Kind::P5MetadataFilesGitignored],
            Pattern::PDeadCode => vec![Kind::PDeadCode],
            Pattern::PDeadCodeUnexamined => vec![Kind::PDeadCodeUnexamined],
            Pattern::PUntested => vec![Kind::PUntested],
            Pattern::PUntestedUnexamined => vec![Kind::PUntestedUnexamined],
            Pattern::PLayerViolation => vec![Kind::PLayerViolation],
            Pattern::PLayerViolationUnexamined => vec![Kind::PLayerViolationUnexamined],
            Pattern::P5TestsAssertEmpty => vec![Kind::P5TestsAssertEmpty],
            Pattern::P5LivePathStranded => vec![Kind::P5LivePathStranded],
            Pattern::P5LivePathUnexamined => each(UnexaminedScope::ALL, Kind::P5LivePathUnexamined),
            Pattern::PTodo => each(PtodoKind::ALL, Kind::PTodo),
            Pattern::PDsSentinel => vec![Kind::PDsSentinel],
            Pattern::PDiag => each(PdiagKind::ALL, Kind::PDiag),
            Pattern::PDocCover => each(PdocCoverKind::ALL, Kind::PDocCover),
            Pattern::PDeliveredCheckPath => {
                each(PdeliveredCheckKind::ALL, Kind::PDeliveredCheckPath)
            }
            Pattern::PManifestCite => each(PciteKind::ALL, Kind::PManifestCite),
            Pattern::PPrdStatus => each(PprdStatusKind::ALL, Kind::PPrdStatus),
            Pattern::PLineCite => each(PlineCiteKind::ALL, Kind::PLineCite),
            Pattern::POldCoreHold => each(PoldCoreKind::ALL, Kind::POldCoreHold),
        }
    }

    pub const fn pattern(self) -> Pattern {
        match self {
            Kind::P5PhantomDone => Pattern::P5PhantomDone,
            Kind::P2ConsumerStub => Pattern::P2ConsumerStub,
            Kind::P1ProducerOrphan => Pattern::P1ProducerOrphan,
            Kind::P1TaskUnexamined(_) => Pattern::P1TaskUnexamined,
            Kind::P5MetadataFilesGitignored => Pattern::P5MetadataFilesGitignored,
            Kind::PDeadCode => Pattern::PDeadCode,
            Kind::PDeadCodeUnexamined => Pattern::PDeadCodeUnexamined,
            Kind::PUntested => Pattern::PUntested,
            Kind::PUntestedUnexamined => Pattern::PUntestedUnexamined,
            Kind::PLayerViolation => Pattern::PLayerViolation,
            Kind::PLayerViolationUnexamined => Pattern::PLayerViolationUnexamined,
            Kind::P5TestsAssertEmpty => Pattern::P5TestsAssertEmpty,
            Kind::P5LivePathStranded => Pattern::P5LivePathStranded,
            Kind::P5LivePathUnexamined(_) => Pattern::P5LivePathUnexamined,
            Kind::PTodo(_) => Pattern::PTodo,
            Kind::PDsSentinel => Pattern::PDsSentinel,
            Kind::PDiag(_) => Pattern::PDiag,
            Kind::PDocCover(_) => Pattern::PDocCover,
            Kind::PDeliveredCheckPath(_) => Pattern::PDeliveredCheckPath,
            Kind::PManifestCite(_) => Pattern::PManifestCite,
            Kind::PPrdStatus(_) => Pattern::PPrdStatus,
            Kind::PLineCite(_) => Pattern::PLineCite,
            Kind::POldCoreHold(_) => Pattern::POldCoreHold,
            Kind::Unexamined { pattern } => pattern,
        }
    }

    /// The kind's token: the prefix of a Prefixed summary, and the kind's
    /// name on the wire for a Bare one.
    pub const fn token(self) -> &'static str {
        match self {
            Kind::P5PhantomDone => "phantom-done",
            Kind::P2ConsumerStub => "consumer-stub",
            Kind::P1ProducerOrphan => "producer-orphan",
            Kind::P1TaskUnexamined(_) => "task-unexamined",
            Kind::P5MetadataFilesGitignored => "metadata-files-gitignored",
            Kind::PDeadCode => "dead-code",
            Kind::PDeadCodeUnexamined => "dead-code-unexamined",
            Kind::PUntested => "untested",
            Kind::PUntestedUnexamined => "untested-unexamined",
            Kind::PLayerViolation => "layer-violation",
            Kind::PLayerViolationUnexamined => "layer-violation-unexamined",
            Kind::P5TestsAssertEmpty => "tests-assert-empty",
            Kind::P5LivePathStranded => "live-path-stranded",
            Kind::P5LivePathUnexamined(_) => "live-path-unexamined",
            Kind::PTodo(kind) => kind.token(),
            Kind::PDsSentinel => "ds-sentinel",
            Kind::PDiag(kind) => kind.token(),
            Kind::PDocCover(kind) => kind.token(),
            Kind::PDeliveredCheckPath(kind) => kind.token(),
            Kind::PManifestCite(kind) => kind.token(),
            Kind::PPrdStatus(kind) => kind.token(),
            Kind::PLineCite(kind) => kind.token(),
            Kind::POldCoreHold(kind) => kind.token(),
            Kind::Unexamined { .. } => "unexamined",
        }
    }

    pub const fn locus(self) -> Locus {
        use Locus::{Line, Path, Run, Task};
        match self {
            Kind::P5PhantomDone
            | Kind::P2ConsumerStub
            | Kind::P1ProducerOrphan
            | Kind::P5MetadataFilesGitignored
            | Kind::P5TestsAssertEmpty
            | Kind::P5LivePathStranded => Task,
            Kind::P1TaskUnexamined(scope) | Kind::P5LivePathUnexamined(scope) => match scope {
                UnexaminedScope::Task => Task,
                UnexaminedScope::Run => Run,
            },
            Kind::PDeadCodeUnexamined
            | Kind::PUntestedUnexamined
            | Kind::PLayerViolationUnexamined
            | Kind::Unexamined { .. } => Run,
            Kind::PDeadCode | Kind::PUntested | Kind::PDsSentinel => Line,
            Kind::PLayerViolation => Path,
            Kind::PTodo(kind) => match kind {
                PtodoKind::Untracked
                | PtodoKind::MalformedCite
                | PtodoKind::PhantomTracking
                | PtodoKind::BareIgnore
                | PtodoKind::Orphaned
                | PtodoKind::ParkedOnAnchor
                | PtodoKind::UnknownId
                | PtodoKind::GAllowOrphaned
                | PtodoKind::GAllowUnknownId => Line,
                PtodoKind::TaskCitesDeletedPath | PtodoKind::TaskCitesRenamedPath => Task,
            },
            Kind::PDiag(
                PdiagKind::Ratchet
                | PdiagKind::BaselineStale
                | PdiagKind::BaselineUnreadable
                | PdiagKind::CensusEmpty,
            ) => Path,
            Kind::PDocCover(
                PdocCoverKind::UndocumentedName
                | PdocCoverKind::StaleAllowEntry
                | PdocCoverKind::FabricatedName
                | PdocCoverKind::AllowMissingReason
                | PdocCoverKind::StaleBaselineEntry
                | PdocCoverKind::CensusEmpty
                | PdocCoverKind::NoChunks,
            ) => Path,
            Kind::PDeliveredCheckPath(
                PdeliveredCheckKind::UnsatisfiablePath | PdeliveredCheckKind::VacuousAbsentPath,
            ) => Task,
            Kind::PManifestCite(PciteKind::FabricatedCite | PciteKind::AllowMissingReason) => Line,
            Kind::PPrdStatus(kind) => match kind {
                PprdStatusKind::StaleStatusHeader => Path,
                PprdStatusKind::CiteStatusContradiction => Line,
            },
            Kind::PLineCite(kind) => match kind {
                PlineCiteKind::LineCite | PlineCiteKind::AllowMissingReason => Line,
                PlineCiteKind::StaleBaselineEntry | PlineCiteKind::ScopeEmpty => Path,
            },
            Kind::POldCoreHold(kind) => match kind {
                PoldCoreKind::HoldMissed
                | PoldCoreKind::HoldMissedRegistrationOnly
                | PoldCoreKind::HolderState => Task,
                PoldCoreKind::HoldListInvalid => Path,
            },
        }
    }

    pub const fn layout(self) -> Layout {
        const PREFIXED: Layout = Layout::Prefixed { line: false };
        const PREFIXED_LINE: Layout = Layout::Prefixed { line: true };
        match self {
            Kind::P5PhantomDone
            | Kind::P2ConsumerStub
            | Kind::P5MetadataFilesGitignored
            | Kind::P5TestsAssertEmpty
            | Kind::P5LivePathStranded
            | Kind::PDeadCode
            | Kind::PUntested
            | Kind::PLayerViolation => Layout::Bare,
            Kind::P1ProducerOrphan
            | Kind::P1TaskUnexamined(_)
            | Kind::P5LivePathUnexamined(_)
            | Kind::PDeadCodeUnexamined
            | Kind::PUntestedUnexamined
            | Kind::PLayerViolationUnexamined
            | Kind::PDiag(_)
            | Kind::PDocCover(_)
            | Kind::PDeliveredCheckPath(_)
            | Kind::PManifestCite(_)
            | Kind::PPrdStatus(_)
            | Kind::PLineCite(_)
            | Kind::POldCoreHold(_)
            | Kind::Unexamined { .. } => PREFIXED,
            Kind::PDsSentinel => PREFIXED_LINE,
            Kind::PTodo(_) => Layout::Prefixed {
                line: matches!(self.locus(), Locus::Line),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    const PREFIXED: Layout = Layout::Prefixed { line: false };
    const PREFIXED_LINE: Layout = Layout::Prefixed { line: true };

    /// Every kind with its expected `(pattern, token, locus, layout)`. The
    /// tokens are the summary prefixes the detectors emit, byte for byte.
    fn table() -> Vec<(Kind, Pattern, &'static str, Locus, Layout)> {
        let mut rows = detector_rows();
        rows.extend(
            Pattern::ALL
                .iter()
                .filter(|pattern| !UNEXAMINED_RECORD_PATTERNS.contains(pattern))
                .map(|&pattern| {
                    (
                        Kind::Unexamined { pattern },
                        pattern,
                        "unexamined",
                        Locus::Run,
                        PREFIXED,
                    )
                }),
        );
        rows
    }

    /// The patterns whose own kinds record an unexamined detector, so no
    /// [`Kind::Unexamined`] row exists for them.
    const UNEXAMINED_RECORD_PATTERNS: [Pattern; 5] = [
        Pattern::P1TaskUnexamined,
        Pattern::P5LivePathUnexamined,
        Pattern::PDeadCodeUnexamined,
        Pattern::PUntestedUnexamined,
        Pattern::PLayerViolationUnexamined,
    ];

    /// [`table`]'s rows a detector emits: all but the dispatcher's
    /// [`Kind::Unexamined`] row of each pattern.
    fn detector_rows() -> Vec<(Kind, Pattern, &'static str, Locus, Layout)> {
        use Locus::{Line, Path, Run, Task};
        use Pattern as P;
        vec![
            (
                Kind::PTodo(PtodoKind::Untracked),
                P::PTodo,
                "untracked",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PTodo(PtodoKind::MalformedCite),
                P::PTodo,
                "malformed-cite",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PTodo(PtodoKind::PhantomTracking),
                P::PTodo,
                "phantom-tracking",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PTodo(PtodoKind::BareIgnore),
                P::PTodo,
                "bare-ignore",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PTodo(PtodoKind::Orphaned),
                P::PTodo,
                "orphaned",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PTodo(PtodoKind::ParkedOnAnchor),
                P::PTodo,
                "parked-on-anchor",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PTodo(PtodoKind::UnknownId),
                P::PTodo,
                "unknown-id",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PTodo(PtodoKind::GAllowOrphaned),
                P::PTodo,
                "g-allow-orphaned",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PTodo(PtodoKind::GAllowUnknownId),
                P::PTodo,
                "g-allow-unknown-id",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PTodo(PtodoKind::TaskCitesDeletedPath),
                P::PTodo,
                "task-cites-deleted-path",
                Task,
                PREFIXED,
            ),
            (
                Kind::PTodo(PtodoKind::TaskCitesRenamedPath),
                P::PTodo,
                "task-cites-renamed-path",
                Task,
                PREFIXED,
            ),
            (
                Kind::PDsSentinel,
                P::PDsSentinel,
                "ds-sentinel",
                Line,
                PREFIXED_LINE,
            ),
            (
                Kind::PDiag(PdiagKind::Ratchet),
                P::PDiag,
                "pdiag-ratchet",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDiag(PdiagKind::BaselineStale),
                P::PDiag,
                "pdiag-baseline-stale",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDiag(PdiagKind::BaselineUnreadable),
                P::PDiag,
                "pdiag-baseline-unreadable",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDiag(PdiagKind::CensusEmpty),
                P::PDiag,
                "pdiag-census-empty",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDocCover(PdocCoverKind::UndocumentedName),
                P::PDocCover,
                "undocumented-name",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDocCover(PdocCoverKind::StaleAllowEntry),
                P::PDocCover,
                "stale-allow-entry",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDocCover(PdocCoverKind::FabricatedName),
                P::PDocCover,
                "fabricated-name",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDocCover(PdocCoverKind::AllowMissingReason),
                P::PDocCover,
                "allow-missing-reason",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDocCover(PdocCoverKind::StaleBaselineEntry),
                P::PDocCover,
                "stale-baseline-entry",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDocCover(PdocCoverKind::CensusEmpty),
                P::PDocCover,
                "census-empty",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDocCover(PdocCoverKind::NoChunks),
                P::PDocCover,
                "no-chunks",
                Path,
                PREFIXED,
            ),
            (
                Kind::PDeliveredCheckPath(PdeliveredCheckKind::UnsatisfiablePath),
                P::PDeliveredCheckPath,
                "delivered-check-unsatisfiable-path",
                Task,
                PREFIXED,
            ),
            (
                Kind::PDeliveredCheckPath(PdeliveredCheckKind::VacuousAbsentPath),
                P::PDeliveredCheckPath,
                "delivered-check-vacuous-absent-path",
                Task,
                PREFIXED,
            ),
            (
                Kind::PManifestCite(PciteKind::FabricatedCite),
                P::PManifestCite,
                "fabricated-cite",
                Line,
                PREFIXED,
            ),
            (
                Kind::PManifestCite(PciteKind::AllowMissingReason),
                P::PManifestCite,
                "allow-missing-reason",
                Line,
                PREFIXED,
            ),
            (
                Kind::PPrdStatus(PprdStatusKind::StaleStatusHeader),
                P::PPrdStatus,
                "stale-status-header",
                Path,
                PREFIXED,
            ),
            (
                Kind::PPrdStatus(PprdStatusKind::CiteStatusContradiction),
                P::PPrdStatus,
                "cite-status-contradiction",
                Line,
                PREFIXED,
            ),
            (
                Kind::PLineCite(PlineCiteKind::LineCite),
                P::PLineCite,
                "line-cite",
                Line,
                PREFIXED,
            ),
            (
                Kind::PLineCite(PlineCiteKind::AllowMissingReason),
                P::PLineCite,
                "allow-missing-reason",
                Line,
                PREFIXED,
            ),
            (
                Kind::PLineCite(PlineCiteKind::StaleBaselineEntry),
                P::PLineCite,
                "stale-baseline-entry",
                Path,
                PREFIXED,
            ),
            (
                Kind::PLineCite(PlineCiteKind::ScopeEmpty),
                P::PLineCite,
                "scope-empty",
                Path,
                PREFIXED,
            ),
            (
                Kind::POldCoreHold(PoldCoreKind::HoldMissed),
                P::POldCoreHold,
                "hold-missed",
                Task,
                PREFIXED,
            ),
            (
                Kind::POldCoreHold(PoldCoreKind::HoldMissedRegistrationOnly),
                P::POldCoreHold,
                "hold-missed-registration-only",
                Task,
                PREFIXED,
            ),
            (
                Kind::POldCoreHold(PoldCoreKind::HolderState),
                P::POldCoreHold,
                "holder-state",
                Task,
                PREFIXED,
            ),
            (
                Kind::POldCoreHold(PoldCoreKind::HoldListInvalid),
                P::POldCoreHold,
                "hold-list-invalid",
                Path,
                PREFIXED,
            ),
            (
                Kind::P1ProducerOrphan,
                P::P1ProducerOrphan,
                "producer-orphan",
                Task,
                PREFIXED,
            ),
            (
                Kind::P1TaskUnexamined(UnexaminedScope::Task),
                P::P1TaskUnexamined,
                "task-unexamined",
                Task,
                PREFIXED,
            ),
            (
                Kind::P1TaskUnexamined(UnexaminedScope::Run),
                P::P1TaskUnexamined,
                "task-unexamined",
                Run,
                PREFIXED,
            ),
            (
                Kind::P5LivePathUnexamined(UnexaminedScope::Task),
                P::P5LivePathUnexamined,
                "live-path-unexamined",
                Task,
                PREFIXED,
            ),
            (
                Kind::P5LivePathUnexamined(UnexaminedScope::Run),
                P::P5LivePathUnexamined,
                "live-path-unexamined",
                Run,
                PREFIXED,
            ),
            (
                Kind::PDeadCodeUnexamined,
                P::PDeadCodeUnexamined,
                "dead-code-unexamined",
                Run,
                PREFIXED,
            ),
            (
                Kind::PUntestedUnexamined,
                P::PUntestedUnexamined,
                "untested-unexamined",
                Run,
                PREFIXED,
            ),
            (
                Kind::PLayerViolationUnexamined,
                P::PLayerViolationUnexamined,
                "layer-violation-unexamined",
                Run,
                PREFIXED,
            ),
            (
                Kind::P2ConsumerStub,
                P::P2ConsumerStub,
                "consumer-stub",
                Task,
                Layout::Bare,
            ),
            (
                Kind::P5PhantomDone,
                P::P5PhantomDone,
                "phantom-done",
                Task,
                Layout::Bare,
            ),
            (
                Kind::P5MetadataFilesGitignored,
                P::P5MetadataFilesGitignored,
                "metadata-files-gitignored",
                Task,
                Layout::Bare,
            ),
            (
                Kind::P5TestsAssertEmpty,
                P::P5TestsAssertEmpty,
                "tests-assert-empty",
                Task,
                Layout::Bare,
            ),
            (
                Kind::P5LivePathStranded,
                P::P5LivePathStranded,
                "live-path-stranded",
                Task,
                Layout::Bare,
            ),
            (
                Kind::PDeadCode,
                P::PDeadCode,
                "dead-code",
                Line,
                Layout::Bare,
            ),
            (
                Kind::PUntested,
                P::PUntested,
                "untested",
                Line,
                Layout::Bare,
            ),
            (
                Kind::PLayerViolation,
                P::PLayerViolation,
                "layer-violation",
                Path,
                Layout::Bare,
            ),
        ]
    }

    #[test]
    fn every_kind_has_its_pattern_token_locus_and_layout() {
        for (kind, pattern, token, locus, layout) in table() {
            assert_eq!(
                (kind.pattern(), kind.token(), kind.locus(), kind.layout()),
                (pattern, token, locus, layout),
                "{kind:?}",
            );
        }
    }

    #[test]
    fn all_yields_exactly_the_tables_kinds() {
        let all: Vec<Kind> = Kind::all().collect();
        let all_set: HashSet<Kind> = all.iter().copied().collect();
        assert_eq!(all.len(), all_set.len(), "Kind::all() repeats a kind");
        let table_set: HashSet<Kind> = table().into_iter().map(|row| row.0).collect();
        assert_eq!(all_set, table_set);
    }

    /// Each detector's `ALL` is exactly the kinds of its own pattern.
    #[test]
    fn each_detector_all_is_exactly_its_own_rows() {
        fn rows_of(pattern: Pattern) -> HashSet<Kind> {
            detector_rows()
                .into_iter()
                .filter(|row| row.1 == pattern)
                .map(|row| row.0)
                .collect()
        }
        fn set<T: Copy>(all: &[T], wrap: fn(T) -> Kind) -> HashSet<Kind> {
            all.iter().copied().map(wrap).collect()
        }
        assert_eq!(set(PtodoKind::ALL, Kind::PTodo), rows_of(Pattern::PTodo));
        assert_eq!(set(PdiagKind::ALL, Kind::PDiag), rows_of(Pattern::PDiag));
        assert_eq!(
            set(PdocCoverKind::ALL, Kind::PDocCover),
            rows_of(Pattern::PDocCover)
        );
        assert_eq!(
            set(PdeliveredCheckKind::ALL, Kind::PDeliveredCheckPath),
            rows_of(Pattern::PDeliveredCheckPath),
        );
        assert_eq!(
            set(PciteKind::ALL, Kind::PManifestCite),
            rows_of(Pattern::PManifestCite)
        );
        assert_eq!(
            set(PprdStatusKind::ALL, Kind::PPrdStatus),
            rows_of(Pattern::PPrdStatus)
        );
        assert_eq!(
            set(PlineCiteKind::ALL, Kind::PLineCite),
            rows_of(Pattern::PLineCite)
        );
        assert_eq!(
            set(PoldCoreKind::ALL, Kind::POldCoreHold),
            rows_of(Pattern::POldCoreHold)
        );
        assert_eq!(
            set(UnexaminedScope::ALL, Kind::P1TaskUnexamined),
            rows_of(Pattern::P1TaskUnexamined),
        );
        assert_eq!(
            set(UnexaminedScope::ALL, Kind::P5LivePathUnexamined),
            rows_of(Pattern::P5LivePathUnexamined),
        );
        assert_eq!(PtodoKind::ALL.len(), 11);
    }

    #[test]
    fn every_pattern_is_the_pattern_of_some_kind() {
        let covered: HashSet<Pattern> = Kind::all().map(Kind::pattern).collect();
        for pattern in Pattern::ALL {
            assert!(covered.contains(pattern), "no Kind has pattern {pattern:?}");
        }
        assert_eq!(Pattern::ALL.len(), 23);
    }

    /// A summary numbers its line only when the finding is about a line.
    #[test]
    fn a_line_numbered_layout_belongs_to_a_line_kind() {
        for kind in Kind::all() {
            if kind.layout() == (Layout::Prefixed { line: true }) {
                assert_eq!(kind.locus(), Locus::Line, "{kind:?}");
            }
        }
    }

    /// `(pattern, token, locus)` identifies a kind. `(pattern, token)` alone
    /// is shared only by the two scopes of each unexamined pattern.
    #[test]
    fn pattern_token_and_locus_identify_a_kind() {
        let mut by_triple: HashMap<(Pattern, &str, Locus), Kind> = HashMap::new();
        let mut by_pair: HashMap<(Pattern, &str), Vec<Kind>> = HashMap::new();
        for kind in Kind::all() {
            if let Some(other) =
                by_triple.insert((kind.pattern(), kind.token(), kind.locus()), kind)
            {
                panic!("{kind:?} and {other:?} share (pattern, token, locus)");
            }
            by_pair
                .entry((kind.pattern(), kind.token()))
                .or_default()
                .push(kind);
        }
        let shared: HashSet<Vec<Kind>> = by_pair
            .into_values()
            .filter(|kinds| kinds.len() > 1)
            .collect();
        let expected: HashSet<Vec<Kind>> = [Kind::P1TaskUnexamined, Kind::P5LivePathUnexamined]
            .into_iter()
            .map(|wrap| UnexaminedScope::ALL.iter().copied().map(wrap).collect())
            .collect();
        assert_eq!(shared, expected);
    }

    #[test]
    fn the_g_allow_kinds_are_the_two_owner_cite_kinds() {
        let g_allow: Vec<PtodoKind> = PtodoKind::ALL
            .iter()
            .copied()
            .filter(|kind| kind.is_g_allow())
            .collect();
        assert_eq!(
            g_allow,
            [PtodoKind::GAllowOrphaned, PtodoKind::GAllowUnknownId]
        );
    }
}
