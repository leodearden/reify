# F-infra — audit cadence + tracking infrastructure (design)

**Date:** 2026-05-12
**Status:** design landed; implementation session follows
**Scope marker:** complementary to `/prd` (upstream-of-orchestrator gates A/D/E/H + grammar) and to G (corpus-level reviewer lint). F-infra is the **downstream** half — catches incomplete/ill-formed implementation chains that slip past `/prd` at any later lifecycle stage. F operates at task-state-transition time and on a periodic sweep, not at PRD-authoring time.

Audit terminology in this doc follows `preferences_implementation_chain_naming.md`: "incomplete/ill-formed implementation chain". Sub-shapes (Type A producer-orphan, Type B consumer-with-stub, Type C both-built-not-bridged) per `phase-3-scaffold-pattern-critique.md` §1.3.

## 1. Scope

**First-slice patterns** (Q-F-8 answer): **P1 + P2 + P5**.

| Pattern | What | Source |
|---|---|---|
| **P1** | Type-A producer-orphan: public symbol introduced; only test callers; no downstream consumer task queued. | `phase-3-scaffold-pattern-critique.md` §1.3 Type A; cluster C-02, C-04, C-10, C-43 endemics. |
| **P2** | Type-B consumer-with-stub: consumer-side code calls into a deliberate placeholder (TODO marker, `Value::Undef` arm, `unimplemented!()`, `task_X_pending` warn). | Type B; cluster C-25 build_doc_model, C-44 stress alias, C-39 Manifold hook. |
| **P5** | Phantom-done: `set_task_status(done)` accepted on a task whose `metadata.files` don't match the diff on main, OR `done_provenance.kind=found_on_main` on a branch with zero commits diff vs. main. | `procedural_runs_db_forensics.md`; six already-witnessed incidents may05–may11. |

**Deferred to follow-up F-infra slices** (NOT in first-implement scope):

| Pattern | Why deferred |
|---|---|
| **P3** Type-C both-built-not-bridged | Needs cross-PRD seam metadata that `/prd`'s `consumer_ref` only partly captures. Revisit once `/prd`-decomposed PRDs accumulate. |
| **P4** Grammar fiction | Already enforced by `/prd` G3 (tree-sitter parse gate at PRD-authoring time). No downstream re-check needed. |
| **P6** Contested seam ownership | Already enforced by `/prd` G4. Manual gap-register curation handles legacy unresolved seams. |
| **P7** PRD-vs-shipped drift | Requires test-band analysis or per-PRD assertion checking. Out of scope without a separate language-level invariant. |

The portfolio (`preferences_implementation_chain_portfolio.md`) frames F as "audit cadence + tracking infra". This first slice realizes that framing for the three highest-signal patterns; it is **not** a re-implementation of the full Phase-2 sweep.

## 2. Trigger surface (Q-F-1)

Three triggers, escalating in confidence:

1. **Pre-done gate via fused-memory MCP** (primary). All `set_task_status(done)` calls route through fused-memory (per CLAUDE.md task-routing policy). A pre-write validator hook calls F's fast subset before the state transition. **The hook does not exist yet** — see §11 dependency D-1: implement session queues a dark-factory task to add it.
   - F's pre-done check runs **only P5** in-line (cheap: bounded SQL query + a `git log` + a `metadata.files` diff). P5 is the only pattern whose evidence is local to the just-closing task and whose false-positive rate is low enough to gate state transition.
   - On P5 detection: hook returns Err, set_task_status raises, the orchestrator workflow's done-transition aborts. F emits an `mcp__escalation__escalate_info` ticket with evidence and the offending task id.
2. **Periodic sweep via `/audit`** (secondary). The `/audit` skill (§3) runs the full P1+P2+P5 pass over the whole task corpus. (2026-11-01) The original configurable window (default: last 14 days of `done` task flips) was deleted by #8807 with `--since`: whole-corpus sweeps are the contract. Cadence is human-driven (weekly or per-release), not cron-automated in slice 1 — Reify is solo OSS; a cron daemon adds infra without commensurate value. Cron-isation is a v2 follow-up.
3. **`/review`-invoked** (tertiary). The existing `/review` skill's Phase 2 (architectural coherence) calls `/audit` as one of its passes (Q-F-4 answer). F's findings become Phase-2 evidence; `/review`'s Phase 3 triage routes them per F's severity ladder.

Pre-done is the only state-blocking trigger. The other two are advisory and produce follow-up tasks / log entries.

## 3. Architecture (Q-F-4)

F-infra ships as **two artifacts**:

1. **`reify-audit` library** (Rust crate at `crates/reify-audit/`) — the detector core. Three modules: `p1_producer_orphan`, `p2_consumer_stub`, `p5_phantom_done`. Each exposes `fn check(ctx: AuditContext) -> Vec<Finding>`. `AuditContext` carries: project root, target task id (Option), jcodemunch client handle, fused-memory client handle, runs.db path. The crate is pure logic; no scheduler, no MCP server.
2. **`/audit` skill** (`.claude/skills/audit/`) — the human entry point + glue. Invokes the library, formats findings, files follow-ups via fused-memory, escalates via `mcp__escalation__*`, writes time-series JSON. Modes:
   - `/audit` (no args) — full sweep over the whole task corpus.
   - `/audit --task <id>` — single-task spot-check (matches pre-done-hook semantics; debugging aid).
   - (2026-11-01) `/audit --since <date>` was deleted by #8807: whole-corpus sweeps are the contract.
   - `/audit --pattern P1|P2|P5` — restrict patterns.

The pre-done hook (D-1) calls `reify-audit::check_pre_done(task_id)` directly — no skill invocation. The skill exists for human-driven sweeps and `/review` composition.

**Why a Rust library, not a Python script:** the pre-done hook lives inside fused-memory's MCP request path. Whichever language the hook is written in, it must be callable from the same process. Rust is the language of the Reify side of the boundary; a shared library callable both from a small CLI (which `/audit` shells out to) and from a dark-factory FFI shim (or subprocess) is the cleanest split. Slice 1 may implement the library + CLI; the dark-factory shim is a sub-task of D-1.

## 4. Data substrate (Q-F-2 / Q-F-6)

Hybrid (Q-F-2 answer): jcodemunch + task-metadata + runs.db SQL.

| Source | Used for | Notes |
|---|---|---|
| **jcodemunch MCP** (`mcp__jcodemunch__find_unused_paths`, `find_references`, `get_changed_symbols`, `get_symbol_provenance`) | P1: identify newly-introduced public symbols + check for non-test callers. P2 (assist): trace stub-marker symbols back to declarations. | Requires repo index to be fresh. F's invocation does `mcp__jcodemunch__index_repo` if last-indexed mtime > 24h. |
| **Task metadata** (fused-memory `get_task`, `get_tasks`, `get_statuses`) | P1: filter orphan candidates by checking whether a downstream task with `consumer_ref` pointing at this task's PRD/symbol exists. P5: read `metadata.files`, `done_provenance`. | `/prd`-decomposed tasks carry `consumer_ref` + `user_observable_signal` + `grammar_confirmed`. Pre-`/prd` legacy tasks lack these; F gracefully degrades to symbol-only signal. |
| **`data/orchestrator/runs.db` SQL** | P5: `events`, `task_results`, `done_provenance` tables. SQL templates in `procedural_runs_db_forensics.md`. | Reify-local, append-only, well-indexed. |
| **`git log main --grep "<task-id>"` + `git diff main..task-branch`** | P5 corroboration: when `metadata.files` claim mismatches diff on main. | Bounded queries; cheap. |
| **Workspace grep** (`rg`) | P2: scan for TODO/unimplemented/`Value::Undef`/`task_X_pending` markers in just-touched files. | Filtered to `metadata.files` set + extensions `*.rs`/`*.ts`/`*.ri`. |

Graph-walk invariant (Q-F-6) is **not** an explicit dependency-DAG walk in slice 1 — `/prd`'s `consumer_ref` metadata is the cheaper proxy. A full task-DAG walk is a slice-2 addition once enough `/prd`-decomposed PRDs exist that the graph is dense.

## 5. Invariants enforced (per pattern)

### P1 — Type-A producer-orphan

**Invariant:** For every public symbol introduced by a `done` task's `metadata.files` diff, at least one of:
- a non-test caller exists in the workspace (jcodemunch `find_references` filtered to non-`*/tests/*` paths), OR
- a `pending`, `in-progress`, or `review` task with `consumer_ref` referencing the producing PRD exists in fused-memory, OR
- the symbol carries `#[allow(dead_code)]` or `#[cfg(test)]`.

**Detector:** `get_changed_symbols(branch=ctx.producer_branch.unwrap_or("main"), since=<task done timestamp>)` → for each new pub symbol, `find_references(symbol)` (scoped to the symbol's declaring file to avoid same-name conflation) → filter to non-test → check task-graph for downstream consumer.

**False-positive guards:**
- Grace window: producer-orphan flagged only if **>14 days** have passed since done-flip with no consumer landing AND no consumer task pending. Inside the window: log only (low severity).
- Foundation tasks: if the task's PRD section header matches `## Phase N (foundation)` or task metadata has `audit_foundation=true`, suppress with note.
- Stdlib `.ri` definitions are scope-excluded (every `structure_def` is technically "orphan" until something calls it).

**Severity:** medium (after grace window) → file follow-up. low (within grace window) → log.

### P2 — Type-B consumer-with-stub

**Invariant:** For every file in a just-closing task's `metadata.files`, no NEW marker matching the stub pattern is introduced relative to `main` pre-task-branch:
- `TODO\(.*pending\)` / `TODO\(post-\w+\)` / `TODO\(.*later\)` / `TODO\(task_\d+\)`
- `unimplemented!\(`
- `panic!\(.*not yet`
- `tracing::warn!\(reason="task_\w+_pending"`
- explicit `Value::Undef` arms with comment containing `pending|stub|placeholder`
- `// stub`, `// placeholder`, `// fixme` (line-comment form)

**Detector:** `git diff main..task-branch` filtered to `metadata.files`; grep for stub patterns on **added** lines (`^+` in diff); report each match with file:line + matched pattern. A task whose branch is reaped is read from its merge commit's first-parent diff instead; because that diff is historical, its markers are reported only while the (trimmed) line is still present in the file on `main` — a marker since removed or reworded is gone, not debt. The check fails open: an empty read of `main` counts as "file gone" only when `git ls-tree` confirms `main` no longer tracks the path, so a git error keeps the markers reported rather than silently dropping them. Presence is content membership, not occurrence count: of two identical markers, one since removed, both stay reported while `main` carries the other.

**False-positive guards:**
- Test files (`*/tests/*`, `*_test.rs`, `__tests__/`) excluded.
- Stub-pattern matches that were present in pre-task `main` (i.e. moved code) are excluded — diff-based detection handles this.
- Tasks whose description explicitly names "stub" or "placeholder" in the title (e.g. "Add stub for X") are flagged but with severity downgraded to low.
- The audit crate itself (`crates/reify-audit/`) is excluded: its stub-pattern string literals, detector code and fixtures self-match. This is the same exemption PTODO's §6.8 allowlist applies, held in one constant (`ptodo::AUDIT_CRATE_PREFIX`) so the two lanes cannot drift; like PTODO, P2 therefore does not see a genuine stub anywhere in the crate.
- A line carrying PTODO's inline escape `ptodo:allow` is excluded: it is a reviewed, intentional marker.
- A marker citing (`#NNNN`) a non-terminal task other than the task that introduced it is suppressed: the stub already has a live owner, which PTODO's liveness lane tracks, so a P2 follow-up would duplicate it. Cites of done/cancelled tasks, of tasks absent from the corpus, and of the introducing task itself stay reported. "Introducing task" means the attribution winner (earliest `done_at`, then lowest id, among every task whose diff surfaces the line), so the cited owner re-surfacing the line itself does not turn it into a self-cite.

**Severity:** medium → file follow-up task (carries `audit_cluster=P2`, `audit_origin=2026-05-12+`, `parent_task=<id>`). The follow-up task's title template: `Wire <symbol> consumer (P2 stub introduced in task <id>)`.

### P5 — Phantom-done

**Invariant:** A `done` task's evidence is self-consistent:
- If `done_provenance.kind=merged`: a commit exists on `main` whose tree touches every path in `metadata.files`, AND a `task_completed` event exists for the task in `runs.db`.
- If `done_provenance.kind=found_on_main`: `git log main --grep "<task-id>"` returns at least one commit, AND `git diff main pre-found..main` touches at least one path in `metadata.files`.
- `metadata.files` does not contain gitignored entries (per `project_steward_metadata_files_gitignore_falsepositive.md`).

**Detector:**
- SQL on `runs.db`:
  ```sql
  SELECT t.task_id, t.done_provenance, t.metadata
  FROM task_results t
  WHERE t.status='done'
    AND t.task_id IN (<candidate-ids>);
  ```
- Per row, run the corroboration checks above.
- For pre-done invocations: candidate-ids = `[<incoming task id>]`; for periodic: candidate-ids = every done task in the corpus (the window was deleted by #8807).

**False-positive guards:**
- Convergent fast-forward (sibling-absorbed): if metadata.files diff is empty on main BUT `git log main --grep <id> OR --grep <prd-slug>` returns a sibling-task commit covering the same files, downgrade to low (matches `project_unblock_convergent_ff_worktree_reap.md` pattern).
- Equivalence false-positives on Cargo.lock (per `project_post_merge_equivalence_false_positive_cargo_lock.md`): if the only mismatched file is `Cargo.lock` AND task files exist on main AND tests pass, downgrade to low.

**Severity:** high → escalate via `mcp__escalation__escalate_info` (or block via pre-done hook). The Phase-2 may10 incident catalog (`project_phantom_done_at_reap_premature_followup.md`, `project_phantom_done_metadata_files_strip_may09.md`, etc.) shows ~6 known incidents in the past 2 weeks — this is the highest-signal pattern.

### PDCHECK — `delivered_checks` dead-path

**Invariant:** For every `kind: grep` row in a **non-terminal** task's `metadata.delivered_checks`, at least one path in the row's `paths` resolves against the tracked-file set (an exact tracked file, or a directory prefix of one).

**Detector:** `ls_files()` for the tracked set, plus a read-only (`SQLITE_OPEN_READ_ONLY`) walk of `.taskmaster/tasks/tasks.db`'s `tag = 'master'` rows — the same route all three PTODO DB lanes take. For each row whose paths are *all* absent, `last_commit_for_path` decides whether any of them ever existed; if none did, the row is presumed to name files the task will create and passes.

**Two finding kinds, split on the row's `expect` polarity.** A `git grep` over a pathspec that matches nothing exits 1, and *both* readings of that rc=1 are silent — which is why one detector reports two different defects:

| kind | polarity | how rc=1 reads | consequence | severity |
|---|---|---|---|---|
| `delivered-check-unsatisfiable-path` | `expect: present` | FAILED | every dependent blocks permanently at `DEP_CAPABILITY_NOT_DELIVERED` | **High** |
| `delivered-check-vacuous-absent-path` | `expect: absent` | PASSED | the check succeeds while asserting nothing | **Medium** |

The Medium kind is **not** a weaker version of the High one and must not be "fixed" into silence by a reader who knows only the loud half: a vacuous check is a hole in the gate, and it is invisible by construction — nothing else reports it, because from the runner's side it passed.

**The ANY-match quantifier (load-bearing).** A multi-`paths` row is executed as ONE `git grep -E -e <pattern> <ref> -- <paths...>`, so it matches when ANY path matches; it is not a per-path conjunction. One dead path among live ones therefore leaves the row satisfiable. The detector consequently quantifies over the whole row — every path absent — and emits at most one finding per row; a per-path lane would flag every multi-path row carrying a single stale entry. This contract lives in dark-factory (`orchestrator/src/orchestrator/delivered_checks.py::_run_grep_check`) and is restated here because `delivered_checks` is parsed nowhere in this repo.

**False-positive guards:**
- Terminal (`done` / `cancelled`) tasks are skipped — only a task that can still land can block a dependent.
- Directory and trailing-slash pathspecs count as present when any tracked file lives under them (shared with PTODO's ζ lane via `path_present_in_tracked`, so the two cannot drift).
- A path with no git history passes (presumed to-be-created), which is what keeps healthy post-state rows quiet.
- A rename target that is not itself tracked is never advertised as a repair hint.
- Rename-vs-delete is carried as **evidence**, not as a kind split: it changes only the repair hint, not what is wrong.
- A row carrying git **pathspec magic** (a leading `:`, as in `:(exclude)` / `:!`, or an fnmatch wildcard) is skipped whole. `path_present_in_tracked` models exact-match and directory-prefix membership only, so it would call `crates/reify-ir/src/*.rs` absent while git greps it fine — a High finding against a satisfiable row, and the lane's only false-positive class. Silence is the fail-safe direction: a pathspec this detector cannot resolve is unclassifiable, not dead.

**Severity / wiring:** **Opt-in via `--pattern PDCHECK`**, and `--task <id>` narrows it to one task — being task-state-shaped it has a task to narrow to, unlike the structural lanes, and the likeliest caller is someone unblocking a single stuck dependent. It is not a member of the no-`--pattern` default sweep. The process exit code is the count of High-severity findings, and the default sweep is what `scripts/reify-audit-predone-wrapper.sh` and the `/audit` skill run — so a High-capable detector there would turn both non-zero the moment any task's check row went stale. Same posture as PDIAG and PDOCCOVER.

**A refuted heuristic — do not rebuild it.** The signal originally sketched for this defect (intersect a row's `paths` with the task's `metadata.files` and flag paths the task's description says it deletes or relocates) was validated against both precedent tasks and fails three ways: it is **direction-blind** (task #5791's `files` holds both the old and the new `arg_acceptance.rs`, so it fires identically on the defect and on its landed fix), it **false-positives** on the cross-crate `lib.rs`/`mod.rs` pairs that nearly every multi-crate Rust task touches, and it has **zero recall on the canonical precedent** — #5799, which permanently blocked #5919, involved no relocation at all and rewrote *lines* in paths with no same-basename sibling. Reading the description prose instead would be an ad-hoc parser over meaningful strings. Path resolvability was chosen because it is deterministic, has no false-positive mode, and is what actually surfaced the live defects on #5778 and #5762.

## 6. Intervention vocabulary (Q-F-3)

Severity ladder:

| Severity | Action | Patterns | Reversibility |
|---|---|---|---|
| **high** | Block done-flip via pre-done hook return-Err + escalate via `mcp__escalation__escalate_info`. Outside hook context: escalate only (task remains done; manual unblock or `done→deferred` flip needed). | P5 verified phantom-done. | None: state transition refused. |
| **medium** | File a deferred follow-up task via `submit_task(planning_mode=True)` + `resolve_ticket`, carrying `audit_cluster=P1\|P2`, `audit_origin=<date>`, `parent_task=<id>`, `policy_ref=feedback_task_chain_user_observable.md`. Title template per pattern. Dedupe: skip if a task with the same `parent_task` + `audit_cluster` exists. | P1 (post-grace), P2. | Reversible: Leo can cancel the follow-up. |
| **low** | Log to `data/audit-runs/<ts>.json` only. No state change. Appears in `/audit` summary report. | P1 (in-grace), P2 (with stub-in-title), P5 (Cargo.lock-only / sibling-absorbed). | n/a. |

Dedupe key for medium follow-ups: `(parent_task_id, audit_cluster, symbol_or_path)`. Stored in `data/audit-runs/index.json` to survive across runs.

## 7. Storage (Q-F-7)

| Artifact | Path | Lifecycle |
|---|---|---|
| Per-run JSON | `data/audit-runs/<iso-timestamp>.json` | Append per `/audit` invocation. Contains: timestamp, scope (task-id/pattern filter), findings list (each with severity, pattern, evidence refs, action taken, task-id-filed-if-any). Gitignored (under `data/`). |
| Findings markdown index | `docs/architecture-audit/audit-findings/<run>/` | Per-run, human-readable; one `<finding-id>.md` per medium-or-high finding for browsability. Slice-1 v1: omit; slice-2 add if `data/audit-runs/*.json` proves unbrowsable. **Slice 1 keeps only the JSON time-series; markdown is on-demand via `/audit --format markdown`.** |
| `gap-register.md` | `docs/architecture-audit/gap-register.md` | Phase-3 manual curation only. F-infra does **not** auto-promote findings into GR-IDs. Leo or a synthesis session reviews `data/audit-runs/*.json`, promotes the load-bearing ones to GR-IDs. |
| Dedupe index | `data/audit-runs/index.json` | `(parent_task_id, audit_cluster, symbol_or_path) → finding_id` map. Append-only; rewrite on each run. |
| Follow-up task back-reference | task `metadata.audit_origin`, `metadata.audit_cluster`, `metadata.parent_task` | Standard task metadata; queryable via fused-memory `get_task`. |

Time-series JSON enables "regression rate going up or down?" queries (Q-F-7 prompt). Slice-1 leaves the analysis to Leo + ad-hoc `jq`; a `/audit --trend` summarisation is a slice-2 nice-to-have.

## 8. Interaction with existing infra

### 8.1 `/prd` (upstream)

F **consumes** the metadata `/prd` decompose writes: `user_observable_signal`, `consumer_ref`, `grammar_confirmed`. P1's "downstream consumer task exists" check inspects `consumer_ref`. Pre-`/prd` legacy tasks have no `consumer_ref`; F degrades to symbol-only call-graph signal for those (higher false-positive rate is the cost).

F does **not** rewrite `/prd`-written metadata; it only reads.

### 8.2 `/review` (peer)

`/review`'s Phase 2 ("Architectural Coherence") historically does its own stub-pattern scanning ad-hoc. After F lands, `/review` Phase 2 invokes `/audit --pattern P1,P2,P5` (whole task corpus) and folds findings into Phase 2's report. `/review` Phase 3 triage continues to do task creation; F's medium-severity finder also creates tasks, so dedupe via the index in §7 prevents double-filing.

(2026-11-01) `review/briefing.yaml`'s `audit.window_days` (default 14) is still live: dark-factory `/review` Phase 2 Step 1 derives a full review's `--since` from it. Since #8807 the `/audit` skill drops that `--since` before invoking the CLI, so the knob is inert. Dark-factory follow-up tkt_0RWFJ0Z5EKQ18KH7E9G392WP3Z owns ending that derivation and retiring the knob from dark-factory's briefing schema; it edits no reify file, so deleting the key from `review/briefing.yaml` afterwards is owned by reify follow-up #9767.

### 8.3 Orchestrator (downstream)

The orchestrator does **not** read F's metadata or findings directly. The only orchestrator-side change required is the **pre-done MCP hook** (D-1) — the orchestrator's task-workflow continues to call `set_task_status(done)` exactly as today; the hook intercepts at fused-memory layer.

If the pre-done hook returns Err, `set_task_status` raises an exception; the orchestrator's task-workflow handles this the same as any other set_task_status failure (workflow retries / escalates per its existing logic). F's escalation parallel-publishes the evidence so the human escalation-watcher loop has full context.

### 8.4 Other adjacent skills

- `/unblock` — F's escalations land in the same queue `/unblock` already drains. No coupling change; `/unblock` becomes one of the manual remediation paths for F-flagged phantom-dones.
- `/orchestrate` — unchanged.
- `/reflect` — F can optionally summarise the session's audit-run deltas if `data/audit-runs/` has new entries.

## 9. Q-F-* resolution table

| Question | Decision |
|---|---|
| **Q-F-1** Trigger granularity | Pre-done MCP hook (primary, escalates **before** state flip; D-1 dependency); periodic `/audit` (human-driven); `/review` Phase-2 calls `/audit`. |
| **Q-F-2** Detector mechanism | Hybrid: jcodemunch (call-graph) + task-metadata (consumer_ref, metadata.files) + runs.db SQL (P5). |
| **Q-F-3** Intervention per pattern | Severity ladder: P5 → high (escalate, block); P1 (post-grace)/P2 → medium (file follow-up); P1 (in-grace)/P2 (stub-in-title)/P5 (Cargo.lock-only) → low (log). |
| **Q-F-4** /review relationship | Separate `/audit` skill at `.claude/skills/audit/`; `/review` Phase 2 invokes it. |
| **Q-F-5** Task metadata schema additions | None new on the producer side: `/prd` already writes `user_observable_signal`, `consumer_ref`, `grammar_confirmed`. F adds **consumer-side** metadata on its filed follow-up tasks: `audit_cluster`, `audit_origin`, `parent_task`, `policy_ref`. |
| **Q-F-6** Graph-walk invariants | Slice 1: `consumer_ref` proxy + jcodemunch `find_references`. Full task-DAG walk deferred to slice 2 once `/prd`-decomposed PRDs accumulate. |
| **Q-F-7** Storage of detected gaps | `data/audit-runs/<ts>.json` time-series (gitignored); follow-up tasks carry back-references in metadata; `gap-register.md` stays human-curated. |
| **Q-F-8** First-slice scope | P1 + P2 + P5. P3/P4/P6/P7 deferred (P4/P6 already covered by `/prd` G3/G4; P7 too hard; P3 needs more `/prd` adoption first). |

## 10. First-slice DAG (what the implement session ships)

```
                 ┌──────────────────────────────────────────────┐
                 │ D-1 dark-factory: pre-done MCP hook surface  │
                 │      (dependency — separate dark-factory PR) │
                 └──────────────────┬───────────────────────────┘
                                    │
       ┌────────────────────────────┼────────────────────────────┐
       ▼                            ▼                            ▼
 T-1 reify-audit              T-2 reify-audit              T-3 reify-audit
     ::p5_phantom_done            ::p2_consumer_stub          ::p1_producer_orphan
     library + tests              library + tests             library + tests
       │                            │                            │
       └────────────────┬───────────┴────────────┬───────────────┘
                        ▼                        ▼
                  T-4 reify-audit-cli       T-5 /audit skill
                  binary + JSON output       (.claude/skills/audit/
                  (callable from D-1         SKILL.md + references/)
                  hook + /audit skill)
                        │                        │
                        └───────────┬────────────┘
                                    ▼
                         T-6 integration smoke:
                         seed three known incidents
                         (one per pattern) from
                         project_phantom_done_*
                         memories; assert detector
                         flags each correctly
                                    │
                                    ▼
                         T-7 /review Phase-2 wires
                         in /audit invocation; smoke
                         test on a curated subset
```

**User-observable signals per leaf** (per `feedback_task_chain_user_observable.md`):

| Task | Signal |
|---|---|
| T-1 P5 | `cargo test -p reify-audit p5::tests` passes; one of the tests seeds a synthetic `runs.db` fixture matching the may09 task 3242 incident and asserts P5 fires. |
| T-2 P2 | `cargo test -p reify-audit p2::tests` passes; fixture asserts the seven canonical stub patterns are detected, the seven non-stub patterns are not. |
| T-3 P1 | `cargo test -p reify-audit p1::tests` passes; fixture asserts producer-orphan detected after grace window expiry, suppressed inside window. |
| T-4 CLI | `target/debug/reify-audit --task 3242` exits non-zero and prints structured JSON-on-stderr matching the P5 expected shape. |
| T-5 `/audit` skill | `/audit --task 3242` (or equivalent test fixture) emits a Markdown report and files no follow-up (because already-done). `/audit` (no args) over a seeded run produces a finding list. |
| T-6 integration | A scripted seed-and-replay test in `tests/audit_integration.rs` reproduces three known incidents and verifies the detector flags each. |
| T-7 `/review` wiring | `/review --phase architecture` smoke-test on a curated commit range produces a Phase 2 report whose architectural-findings section includes /audit's output. |

**D-1 (dependency, NOT in slice 1):** dark-factory task to add a pre-write validator hook to fused-memory's `set_task_status` MCP entry point. The hook calls a configurable subprocess (in Reify's case: `reify-audit --task <id> --pre-done`) and propagates its exit code. The implement session for F-infra **queues this dark-factory task at decomposition time** (per Leo's Q-F-1b answer); slice-1 lands T-1..T-7 against the **hookless** path (periodic + `/review` triggers work; pre-done remains aspirational until D-1 lands).

## 11. Dependencies (pre-implementation)

| ID | Description | Who lands it | Blocking? |
|---|---|---|---|
| D-1 | dark-factory: pre-write validator hook on `set_task_status(done)` in fused-memory MCP. Configurable per-project via env var: `FUSED_MEMORY_PREDONE_HOOK_REIFY=/home/leo/.cargo/bin/reify-audit --task {id} --pre-done`. On exit-code ≠ 0, the MCP call raises and the done-flip is refused. Landed upstream as `fused_memory.middleware.pre_done_hook`. | dark-factory side; implement session queues the task. | **Done 2026-05-16:** D-1 shipped upstream; activated on Reify host via T-8. Subsequently rewired 2026-05-16+ to flow through `scripts/reify-audit-predone-wrapper.sh` (task 3731) after the Taskmaster removal (2026-05-12) left the CLI's dead default pointing at a non-existent path. |
| T-8 | Reify-side activation: set `Environment=FUSED_MEMORY_PREDONE_HOOK_REIFY=/home/leo/src/reify/scripts/reify-audit-predone-wrapper.sh --task {id} --pre-done` in `/home/leo/.config/systemd/user/fused-memory.service`; reload + restart fused-memory; verify via `bash scripts/smoke-predone-hook.sh`. Hook invocation flows through `scripts/reify-audit-predone-wrapper.sh`, which since task 9269 runs the freshness guard and hands the task to the binary's live fused-memory loader (one `get_task`, no snapshot). | Reify side; this task (3675); rewired by task 3731. | **Done 2026-05-16.** The systemd env var was rewired to the wrapper path and the binary reinstalled on 2026-08-30 via `scripts/deploy-reify-audit-predone-hook.sh` (tasks 6939, 6362) — see §11.1.3. |
| D-2 | jcodemunch repo index reasonably fresh (≤24h). F's invocation triggers `mcp__jcodemunch__index_repo` if stale. | F itself manages this. | Non-blocking. |
| D-3 | Confirm `runs.db` schema (task_results, events tables) stable enough to pin SQL queries. | Verify during implementation. | Non-blocking; SQL embedded in T-1. |
| D-4 | `/prd`-decomposed tasks already carry consumer_ref / user_observable_signal / grammar_confirmed. | Already shipped (per `procedural_prd_skill.md`). | Done. |

### 11.1 Activation status (2026-05-16; updated post-task-3731)

The pre-done gating loop is **active** on the Reify host as of 2026-05-16 (F-infra T-8, task 3675). The hook command was subsequently rewired to flow through a snapshot-materializer wrapper (task 3731, 2026-05-16+) after the Taskmaster removal (2026-05-12) left the direct binary invocation pointing at a non-existent default path. Since task 9269 that wrapper materializes no snapshot: it hands the task to the binary's live loader.

- **Systemd unit:** `/home/leo/.config/systemd/user/fused-memory.service`
- **Env var (live, as measured 2026-08-30 — see §11.1.3):** `FUSED_MEMORY_PREDONE_HOOK_REIFY=/home/leo/src/reify/scripts/reify-audit-predone-wrapper.sh --task {id} --pre-done`
- **Wrapper (freshness guard + invoke):** `/home/leo/src/reify/scripts/reify-audit-predone-wrapper.sh` — runs the freshness guard, then `reify-audit --runs-db … --project-root … "$@"`, so on `--pre-done` the binary's live loader fetches the one flipping task with `get_task` (task 9269). The endpoint is the binary's alone (`FUSED_MEMORY_URL`, else its built-in default): the wrapper passes no `--fused-memory-url`, so the env var reaches the binary unshadowed. Before task 9269 the wrapper pulled the whole corpus with `get_tasks` and mapped it through a jq filter into a `--tasks-file` snapshot; under load that fetch measured 87 MB and 12.4 s, past its 10 s curl budget. See §11.2 for the one task-corpus adapter and the `done_at` proxy.
- **Binary:** `/home/leo/.cargo/bin/reify-audit` (installed by `scripts/reify-audit-reinstall.sh` whenever main advances, §11.1.6). With no `--tasks-file` it loads live from fused-memory MCP at `--fused-memory-url` (env `FUSED_MEMORY_URL`) via `load_tasks_from_fused_memory` in `crates/reify-audit/src/bin/reify-audit.rs` and the adapter in `crates/reify-audit/src/fused_memory_client.rs`. `--tasks-file` reads TaskMetadata test fixtures only, per the binary's own `--help`. The raw-binary measurement already recorded in §11.1.3 (`0 findings`, exit 0, no `--tasks-file` needed) corroborates this.
- **Smoke test:** `bash scripts/smoke-predone-hook.sh` (exits 0 when wiring AND wrapper round-trip both succeed; assertion 2.6 catches re-drift back to the raw binary; assertion 4 round-trips the binary directly with an explicit `--tasks-file` — 4a checks a known-pass case exits 0, 4b checks a known-fail case exits non-zero and not 125 — so per §11.1.3 it exercises neither the wrapper nor the live loader and cannot evidence the rewire on its own). Gated hermetically on every merge by `tests/infra/test_smoke_predone_hook.sh`.
- **Reload command:** `systemctl --user daemon-reload && systemctl --user restart fused-memory`
- **Re-deploy path:** `bash scripts/deploy-reify-audit-predone-hook.sh` (task 6939) — idempotent: installs the binary by delegating to `scripts/reify-audit-reinstall.sh --no-escalate` (§11.1.6), asserts freshness, rewrites the systemd `Environment=` line (backing the unit up and refusing ambiguous or duplicated hook lines), reloads + restarts, and re-probes end-to-end. Use it rather than hand-editing the unit; confirm with `bash scripts/smoke-predone-hook.sh`. What the wrapper still uniquely buys over pointing the hook straight at the raw binary is one thing: the freshness guard (`scripts/reify-audit-freshness.sh`), bypassed entirely by a raw invocation, which under the current warn-open policy (§11.1.5) emits an `E_AUDIT_BIN_STALE` advisory and still runs the detector against a stale-but-runnable binary, exiting 125 only for an unrunnable binary (`E_AUDIT_BIN_MISSING`) or an operator-armed `REIFY_AUDIT_FRESHNESS_STRICT=1` — so the raw path's loss is no staleness signal at all, not a lost refusal. Its former second purchase, a stderr WARNING for snapshot rows with `status=="done"` and `done_at==null`, went with the snapshot in task 9269, and dropping it loses nothing: the pre-done path loads only the flipping task, whose pre-transition status is not `done`, so `done_at` is never consulted there, and dark-factory discards the stderr of an rc-0 hook run anyway (§11.1.4). (The `.metadata.done_at` precedence tier, formerly a third item here, has been implemented by the live loader since task 7233 — §11.2.)
- **Procedural memory:** entry keyed `FUSED_MEMORY_PREDONE_HOOK_REIFY systemd activation` in fused-memory memory store

#### 11.1.1 Why the snapshot wrapper? (task 3731; superseded by task 3736)

At task-3731 time the `reify-audit` binary was a pure-logic library (no MCP client, no scheduler). Before task 3731, the CLI defaulted `--tasks-file` to `.taskmaster/tasks/tasks.json`, which was deleted in commit `1402b46c63` (Taskmaster removal, 2026-05-12). Any invocation without an explicit `--tasks-file` silently exited 125 ("infrastructure error") and blocked done-flips. Task 3731's fix (Option 1) made `--tasks-file` required (no default) and concentrated fused-memory coupling at the wrapper boundary: the wrapper materializes a fresh TaskMetadata snapshot via `mcp__fused-memory__get_tasks` before each invocation, which at the time kept the audit crate dependency-free. That rationale was subsequently overtaken by what this section itself called Option 2 — a built-in live loader — landed by task 3736 in commit `462402904f` ("impl(3736): reify-audit loads tasks from fused-memory MCP, not removed tasks.json"), which is why `--tasks-file` is an opt-in override rather than a requirement today; for what the wrapper still buys today, see the **Re-deploy path** bullet above in §11.1.

#### 11.1.2 What the hook subprocess actually receives (task 6345)

Verified read-only against dark-factory. `middleware/pre_done_hook.py`
substitutes exactly one placeholder, `{id}`, over the `shlex.split` tokens
(docstring lines 8-10 and the `run_hook` docstring both state it is the ONLY
one; there is no `.format(`, `%`, or `string.Template` in the module). Launch
is `asyncio.create_subprocess_exec` with no `env=` kwarg, no stdin written,
stdout captured-and-discarded, a 30 s timeout, and `cwd=project_root`.

**The fused-memory fetch gets 10 s of those 30 s (task 9269).** The hook
holds the project's task-mutation write lock for as long as it runs, and a
kill at 30 s surfaces only as `pre_done_hook_timeout`. Before task 9269 the
wrapper's own `get_tasks` curl had a 10 s budget. Now the binary fetches, and
on `--pre-done` it gives its whole fused-memory session (`initialize`,
`notifications/initialized`, `get_task`) one 10 s budget
(`PRE_DONE_FUSED_MEMORY_BUDGET` in `crates/reify-audit/src/bin/reify-audit.rs`).
A stalled fused-memory therefore exits 125 naming the timeout, with the rest of
the 30 s left for the freshness guard and P5's git legs. The sweep path has no
session budget: each request is capped at 30 s, the ceiling on every path.
Pinned by `pre_done_via_http_loader_stalled_get_task_exits_125_inside_the_hook_timeout`
in `crates/reify-audit/tests/cli.rs`, which holds a corroborated `get_task`
reply for 20 s and requires a 125.

`task_interceptor.py` calls the hook at step "2d", BEFORE the write, and
accumulates `done_provenance` in an in-memory `audit_fields` dict that is
persisted only at write time. So the subprocess sees the PRE-transition status
and NO persisted provenance, and receives no task state beyond the id.

Consequence: the `--pre-done` leg is necessarily provenance-free. It
corroborates landing from `task_id` + `metadata.files`. Passing pending
provenance instead would require a cross-repo dark-factory change (a new
placeholder, or an env export) and is out of scope here.

Second correction from the same task: `git diff main..<commit>` is DEGENERATE
once `<commit>` is an ancestor of main. `main..X` is a two-point TREE diff, so
the paths the two trees agree on — post-merge, exactly the paths `X` introduced
— are excluded by construction, and what comes back is the reverse-delta of
whatever landed after `X`. P5 now selects the diff base by ancestry
(`changed_paths_for_claim`): `<commit>^1..<commit>` for a landed commit,
`main..<commit>` for an un-landed branch tip. That is also what makes a
deletion visible, which the pre-done gate's removal/rename rescue depends on.

**Fail-safe direction is INVERTED on this path, and must be corrected for.**
Every git seam in `reify-audit` fail-safes to `false`/empty on error. In the
sweep that converges on "no finding" — the safe direction. On the `--pre-done`
path the same defaults converge on a `High` that REFUSES a state transition, so
an infrastructure hiccup inside the 30 s hook subprocess is otherwise
indistinguishable from a genuine phantom-done. Two guards restore the safe
direction: a one-fork probe that `main` resolves at all
(`git merge-base --is-ancestor main main`), run only once something is already
absent so the healthy flip pays nothing for it; and a truncation flag on the
`PRE_DONE_SIBLING_SCAN_CAP` (50) break, since the corroborating commit may be
one the capped scan never inspected. Either downgrades the refusal to an
advisory `Low` carrying its reason — still emitted and visible, but exit 0, so
it cannot block the flip. **A refusal must rest on evidence actually gathered.**

One consequence for readers of the corroboration legs: `log_grep` matches the
whole commit message but `LOG_GREP_FORMAT` (`%H%x09%s`) returns only the
subject, so the digit-boundary collision filter can only adjudicate hits whose
subject contains the id. A hit matched on the body or a trailer is KEPT
unchanged — dropping it would silently narrow "reject digit collisions" into
"reject every body-only reference".

#### 11.1.3 Live wiring: the raw-binary drift and its remediation (measured 2026-08-28, task 6345; re-measured 2026-08-30, task 6362)

**The drift, as measured 2026-08-28 (task 6345).** The live unit did not match
the **Env var** bullet in §11.1 —
`/home/leo/.config/systemd/user/fused-memory.service:54` read:

```
Environment="FUSED_MEMORY_PREDONE_HOOK_REIFY=/home/leo/.cargo/bin/reify-audit --task {id} --pre-done"
```

— the RAW binary, not the wrapper. Invoking the binary directly skips
`scripts/reify-audit-predone-wrapper.sh`, and with it the REFUSE-mode freshness
guard that would exit 125 rather than run a stale detector; a stale install was
served silently instead. At that measurement `/home/leo/.cargo/bin/reify-audit`
had mtime `2026-06-09 23:32` against `d8e36e3e4c` (2026-08-25), the last commit
touching `crates/reify-audit/` on `main` — ~77 days stale by the guard's own
reference, so the deployed binary could not have contained the `--pre-done` gate
armed in §11.1.4.

- **The wrapper's freshness guard is bypassed on the live hook path.** Invoking
  the binary directly skips `scripts/reify-audit-predone-wrapper.sh`, and with it
  the REFUSE-mode freshness guard that would exit 125 rather than run a stale
  detector; a stale install is served silently instead. (SUPERSEDED as to policy
  by §11.1.5 — the wrapper no longer refuses on staleness, it falls open with an
  alarm. The bypass observation itself stands.) Measured:
  `/home/leo/.cargo/bin/reify-audit` has mtime `2026-06-09 23:32`, while the last
  commit touching `crates/reify-audit/` on `main` is `d8e36e3e4c` (2026-08-25) —
  ~77 days newer, i.e. stale by the guard's own freshness reference.

**Remediation.** Both operator actions — the rewire and the
`cargo install --path crates/reify-audit --root ~/.cargo --force` reinstall —
were carried out by task 6939's `scripts/deploy-reify-audit-predone-hook.sh`,
an idempotent deploy that installs the binary, asserts freshness, rewrites the
unit (backing it up and refusing ambiguous or duplicated hook lines), reloads +
restarts, and re-probes end-to-end. That script is the sanctioned path for any
future re-deploy; the unit must not be hand-edited.

**Post-fix state, measured 2026-08-30 (task 6362).**

- `/home/leo/.config/systemd/user/fused-memory.service:54` now reads
  `Environment="FUSED_MEMORY_PREDONE_HOOK_REIFY=/home/leo/src/reify/scripts/reify-audit-predone-wrapper.sh --task {id} --pre-done"`,
  and the EFFECTIVE environment — `systemctl --user show fused-memory
  --property=Environment`, not merely the on-disk unit — names the wrapper. The
  service is `active`.
- `reify_audit_guard /home/leo/.cargo/bin/reify-audit refuse /home/leo/src/reify`
  exits **0**. The deployed binary has mtime `2026-08-30 16:29`, ahead of
  `848a6c0ded` (2026-08-30T01:19), the last commit touching `crates/reify-audit/`
  on `main` — fresh by the guard's own predicate.
- `bash scripts/smoke-predone-hook.sh` exits 0 on the live host.

- **The freshness check cannot move into the binary.** See the "WHY THE GUARD IS
  EXTERNAL" block in `scripts/reify-audit-freshness.sh`: the staleness to catch
  is precisely a binary built before any guard existed, so a Rust self-check can
  never fire from it. The guard must stay in the caller — which is exactly why
  the hook has to route through the wrapper, and why the drift above was
  bypass-by-construction rather than a mere misconfiguration.
- **Why the drift went unrecorded, and what now catches it.**
  `scripts/smoke-predone-hook.sh` asserted that the env var was set, that its
  first token was executable and survived `--help`, and that the value carried
  `--task` / `{id}` / `--pre-done` — but never that the first token was the
  *wrapper*. It was therefore green under BOTH wirings, and so was worthless
  both as evidence that the rewire had happened and as a guard against silent
  re-drift. Task 6362 closed that gap on two fronts. **Assertion 2.6** now
  requires the hook's first token to be `reify-audit-predone-wrapper.sh`
  (compared by basename, so the check states the routing invariant rather than
  pinning a checkout; placed before the MCP probe so a mis-wired host fails fast
  without touching the network). **Assertion 4** was decoupled from the env var:
  its fixture round-trips now target `$REIFY_AUDIT_BIN` directly, restoring the
  "round-trip the binary, not the wrapper" intent that the rewire had silently
  inverted — routing them through the wrapper had left the seeded `--tasks-file`
  winning only by clap's last-wins precedence, and had made a self-contained
  fixture round-trip depend on a live fused-memory MCP. Both are gated on every
  merge by the hermetic `tests/infra/test_smoke_predone_hook.sh`, which
  PATH-stubs `systemctl` and `curl` and asserts the raw-binary wiring is refused
  and the wrapper wiring is not; the smoke script itself needs a live host and is
  deliberately not part of `scripts/verify.sh`.

#### 11.1.4 Arming the gate: rollout, and why a warn-only soak is silent (2026-08-29, task 6345)

Until this task the `--pre-done` path returned `[]` unconditionally — `check_task`'s
`status == "done"` guard made it structurally unable to fire on the one transition it
exists to gate (§11.1.2). This task converts it, in one step and with no soak, into a
fail-closed blocking gate that is **ARMED by default**. Two properties of the deployment
are worth planning the rollout around; both are measured, not inferred.

- **The break-glass costs the very restart it exists to avoid.**
  `REIFY_AUDIT_PREDONE_WARN_ONLY=1` is read from the hook subprocess's environment, which
  it inherits from fused-memory (§11.1.2: `create_subprocess_exec` with no `env=` kwarg).
  Setting it therefore means editing `~/.config/systemd/user/fused-memory.service` and
  running `systemctl --user daemon-reload && systemctl --user restart fused-memory` — the
  red-tier restart. An operator hit by a misfire mid-incident cannot apply the break-glass
  without the outage it was meant to prevent, so the decision to set it belongs *before*
  the reinstall, not after a misfire.
- **Warn-only makes the gate SILENT on the live hook path, not advisory.** Measured
  read-only against dark-factory
  `fused-memory/src/fused_memory/middleware/pre_done_hook.py`: the subprocess is launched
  with `stdout=PIPE, stderr=PIPE` (so neither stream reaches fused-memory's journal), and
  on `returncode == 0` the function returns `None` immediately — the captured
  `stderr_bytes` is decoded and surfaced only on a NON-zero exit. Warn-only downgrades
  every refusal to `Low` and so exits 0 by construction, which means its
  `[warn-only] pre-done gate: …` line is captured and discarded. The same is true of the
  advisory `Low` the fail-safe guards emit. **A soak run through the live hook observes
  nothing.**

Recommended sequence — all operator actions, outside this repo:

1. **Soak out-of-band, before the reinstall.** The only observational soak available is to
   run the gate directly and read its findings: build the crate on `main` and invoke
   `--task <id> --pre-done --project-root /home/leo/src/reify` against the tasks that are
   about to flip (or run the `/audit` sweep, whose P5 lane shares the corroboration legs).
   Reading exit codes and findings here is what the hook path cannot give you.
2. **If that run is clean**, `cargo install --path crates/reify-audit --root ~/.cargo --force`
   (§11.1.3) and let the gate arm.
3. **If it is not clean**, add `Environment="REIFY_AUDIT_PREDONE_WARN_ONLY=1"` to the unit
   and `daemon-reload && restart fused-memory` *before* the reinstall, so the first live
   exposure cannot block a flip — accepting that it is silent, and that the soak signal
   must still come from step 1.
4. **Disarming is a second restart.** Removing the `Environment=` line to arm the gate for
   real needs another `daemon-reload && restart`; budget it rather than discovering it.

Residual risk is reduced but not removed. The guards in §11.1.2, plus the fallible
`try_path_tracked_on` / `try_log_grep` seams added in this task, mean a git failure now
downgrades to an advisory `Low` rather than refusing — so the misfire surface is a task
whose `metadata.files` genuinely does not correspond to what landed, which is the gate
working as designed. And note the exposure is currently **deferred, not removed**: per
§11.1.3 the live hook still runs the stale 2026-06-09 binary, so the armed gate has zero
live effect until step 2 above is performed.

#### 11.1.5 The freshness guard fails OPEN (2026-09-02, task 7139)

§11.1.3 and §11.1.4 above describe the guard as REFUSE-mode: a stale
`REIFY_AUDIT_BIN` exits 125 "rather than run a stale detector". That policy is
reversed as of this task. A stale-but-runnable binary now emits a
self-describing `E_AUDIT_BIN_STALE` advisory to stderr and the detector runs
anyway; only an **unrunnable** binary (`E_AUDIT_BIN_MISSING`), or an operator
who armed `REIFY_AUDIT_FRESHNESS_STRICT=1`, still exits 125.

**Why: refuse mode was a project-wide outage, not a safeguard.** The wrapper is
a synchronous pre-done hook. Measured read-only against dark-factory
`fused-memory/src/fused_memory/middleware/pre_done_hook.py`: `returncode == 0`
returns `None` and ALLOWS the flip (:222-223); any non-zero rc becomes
`pre_done_hook_rejected` and BLOCKS it. So one stale binary blocked **every**
done-flip in the project until a human ran `cargo install`.

That is not a rare edge. `git log --since=90.days main -- crates/reify-audit`
counts 361 commits — ~4/day — and the freshness reference is the last commit
epoch of that path, so it advances several times a day. Each advance re-wedges
the project. The recorded instance ran **~15.7h** over 2026-08-30/31 (crate
epoch `617a053837` at 17:41 BST; reinstall at 09:25:51 BST the next morning),
and no automated repair path exists. Measured 2026-09-02: the only
`cargo install --path crates/reify-audit` invocation anywhere in `hooks/`,
`scripts/` or `dark-factory-orchestrator.yaml` is in the one-shot, operator-run
`scripts/deploy-reify-audit-predone-hook.sh`. Every other `cargo install` in
the tree installs a DIFFERENT tool (`setup-dev.sh`: sccache, cargo-nextest,
tree-sitter-cli) or is a hint string inside a diagnostic message
(`reify-audit-freshness.sh`, `reify-audit-predone-wrapper.sh`,
`smoke-predone-hook.sh`, `tree-sitter-generate.sh`). And `hooks/` contains only
`main-gate-lib.sh`, `pre-commit`, `pre-merge-commit`, `project-checks` and
`reference-transaction` — there is no post-merge hook to hang a reinstall on.
(Superseded by §11.1.6: since task 7192, `reference-transaction`'s committed
state launches a reinstall whenever main advances.)

**Why the tokens are self-describing.** The outage produced three escalations —
esc-7042-2, esc-6315-2, esc-6120-5 — and all three misattributed it: they
blamed stale `metadata.files` and the `done_provenance` ancestor check, neither
of which was involved. The 125 was cryptic enough that competent triage went to
the wrong subsystem three times. Both message forms therefore now lead with a
stable machine token, state explicitly that this is *infrastructure* and NOT an
audit finding about `metadata.files` or `done_provenance`, carry the exact
one-line remedy, and report the two observed numbers (binary mtime, crate
epoch) — all inside `pre_done_hook.py`'s `_STDERR_CLIP = 2000` (:51), which is
what bounds what a triager actually sees.

**Why not auto-reinstall instead.** The hook runs INSIDE fused-memory's
per-project write lock with a 30s timeout (:25-31, :151), and a release build
of reify-audit does not fit in it: measured for task 7192, 182 s cold and
12.8 s wall incremental at host load 130-220. Inline reinstall would convert a
refusal into a *timeout* refusal and serialize every task mutation on the
project behind a 30s stall per flip. (This paragraph first said the install
pulls the whole reify compiler stack via `reify-test-support`; that was wrong:
`reify-test-support` is a dev-dependency of reify-audit only.) The reinstall
now runs out of band instead, §11.1.6. `scripts/release-sensitive-crates.txt` is likewise the wrong
lever: it declares debug-vs-release TEST scope, never invokes `cargo install`,
and is set-equality-gated by `tests/infra/test_release_scoped_scope.sh`.

**The advisory needs a channel that survives rc 0 (added in review).** Making
the guard exit 0 has a trap of its own, and it is the same one §11.1.4 records
for `REIFY_AUDIT_PREDONE_WARN_ONLY`: `pre_done_hook.py` captures the
subprocess's stderr with `stderr=PIPE` and surfaces it ONLY on a non-zero exit,
so on the live hook path an rc-0 advisory is captured and **discarded**. Left at
stderr alone, fail-open would have traded a loud outage for a *silent* one — at
~4 commits/day the fleet would sit permanently on a stale P5 detector with no
operator-visible signal, and the only thing that ever surfaced the token would
be an attended `deploy-reify-audit-predone-hook.sh` run.

So `reify-audit-predone-wrapper.sh` captures the guard's stderr, re-emits it
verbatim (the rc-125 path is unchanged — that one *is* surfaced) and also
records it on two channels the hook cannot swallow:

1. the **systemd journal**, via `logger -t reify-audit-predone`. The wrapper's
   parent is `fused-memory.service`, so `journalctl --user -t
   reify-audit-predone` shows it with no extra wiring.
2. a **one-line sentinel file** — `REIFY_AUDIT_ADVISORY_SENTINEL`, default
   `${TMPDIR:-/tmp}/reify-audit-predone-advisory.$(id -u)`. Truncate-written,
   never appended, because the condition persists across every done-flip for
   hours-to-days and an append would turn one stale binary into unbounded
   `/tmp` growth. Its **presence** answers "is the fleet running a stale
   detector?", its **mtime** answers "since when?", and a fresh binary writes
   nothing — so absence means healthy.

Both are strictly best-effort and neither can change the exit code: an
observability path that could block a done-flip would reintroduce the outage
this task removed (pinned by Check 9g in
`tests/infra/test_reify_audit_predone_wrapper.sh`, which points the sentinel at
an unwritable path and asserts rc 0). Residual limits, accepted: the sentinel
is host-local and per-uid, nothing sweeps it on a schedule today, and `logger`
is best-effort — a host without it degrades to the sentinel alone. Wiring a
scheduled read-only sweep over the sentinel (the `warm-lane-audit.sh` shape) is
follow-up work, not part of this task.

**A caller typo cannot reinstate the refusal (added in review).**
`reify_audit_guard` had no mode validation, so any unrecognised mode string fell
through to the terminal `return 125` refuse path — one slip at the wrapper's
call site (`warm-open`) would have restored the outage with the OLD cryptic
message. Unknown modes now emit `E_AUDIT_GUARD_BAD_MODE` and are treated as
`warn-open`.

**Consumers diverge deliberately.** Fail-open is right for the unattended
done-flip hot path. It is wrong for an ATTENDED deploy that just claimed to
have installed a fresh binary, so `deploy-reify-audit-predone-hook.sh` step 6
now treats an `E_AUDIT_BIN_STALE` advisory as fatal *regardless of rc* — without
that, a fail-open probe would have reported a green deploy over a stale fleet,
and that script is the `before_done` action of deterministic task #6939.

**Not closed by this task:** a content-derived PREDICATE (the case where a
stale binary looks FRESH). This task changes the POLICY applied once staleness
is detected; the two are orthogonal and compose. Since task 7192 the INSTALLED
binary has a content-derived predicate, its build record (§11.1.6); sibling
task 6642 still owns `target/release`, whose consumers keep the mtime
predicate.

#### 11.1.6 Reinstall when main advances (task 7192, ruled by Leo 2026-11-29)

**Why.** Under §11.1.5's warn-open policy a stale binary no longer blocks
anything, but nothing reinstalled it either, and the mtime predicate was wrong
in both directions. Measured for this task: `E_AUDIT_BIN_STALE` fired 55-229
times a day over 2026-11-14..29, and 22 of the 26 `crates/reify-audit`
landings in the preceding 30 days touched only baselines or tests, which change
nothing in the binary but advance the crate epoch. Meanwhile a fix in a path
dependency (`reify-syntax`, `reify-git-env`, `workspace-feature-union`) never
advanced it.

**The launch.** `hooks/reference-transaction` has a third arm, in the
`committed` state. It reads every ref line and acts only when one is a genuine
`refs/heads/main` move (the same `is_genuine_main_move` test the `prepared`
tripwire applies: old != new, neither all-zero). It then launches the
installer of the main worktree of the repository being updated
(`dirname` of `git rev-parse --path-format=absolute --git-common-dir`, plus
`scripts/reify-audit-reinstall.sh`), only if that file is executable. It runs
`timeout 10 systemd-run --user --no-block --collect --quiet
--unit=reify-audit-reinstall -p RuntimeMaxSec=7200`, logs the launch or its
failure to `reify-main-gate.log` with an `audit-reinstall:` prefix, and always
exits 0. `--no-block` and the timeout keep the merge worker's `update-ref` off
a slow user bus. `--collect` and `RuntimeMaxSec` stop a failed or hung run from
holding the fixed unit name forever. A landing while a run is active collides
on that name by design, and the active run re-checks main before it exits. The
installer-presence test keeps every hook fixture that copies `hooks/` without
the installer inert. Operators opt out through the usual switch resolver
(`gate_switch_on`): `REIFY_AUDIT_REINSTALL_DISABLE=1`,
`git config reify.auditReinstall.disable true`, or the flag file
`<git-common-dir>/reify-audit-reinstall-disable`.

**The installer** (`scripts/reify-audit-reinstall.sh`, idempotent):
- It takes a blocking `flock`, resolves `refs/heads/main`, and does nothing
  when the installed binary's build record is current there.
- Otherwise it checks committed main out, detached, in a dedicated
  `git clone --shared` under `~/.cache/reify-audit-install/src`. It never
  builds the main checkout's work in progress, adds no worktree or config to
  the shared `.git`, and keeps its `target/` between runs, so a rebuild is
  incremental. A build checkout it cannot detach at main (absent, or left
  broken by an interrupted clone) is cloned afresh once, so a broken cache
  heals on the next run rather than failing every run until an operator
  deletes it.
- It builds `--release --locked -p reify-audit --bin reify-audit` (the
  detector only, not the baseline generators). The build goes through the
  tree's own `scripts/canon_run.py`, as the canon trampoline does, under
  `nice -n 10` and `ionice -c 2 -n 7`.
- It uses sccache only through a server that already answers at the sccache
  client's address (`SCCACHE_SERVER_UDS`, else
  `127.0.0.1:${SCCACHE_SERVER_PORT:-4226}`, which `sccache.service` holds),
  probed by a bare connect; with none answering the build runs uncached. It
  never starts a server: one started inside the transient unit would be
  killed with the unit's cgroup when the run ends (the default
  `KillMode=control-group`), under every lane build connected to it
  meanwhile, and would run at sccache's default cache cap instead of the
  unit's (the 2026-06-08 regression recorded in the `sccache.service` unit
  that `scripts/setup-dev.sh` writes). An
  inherited `RUSTC_WRAPPER` is dropped for the same reason. On a host whose
  CANON policy runs a private server, `canon_run.py` composes the wrapper
  itself.
- It installs atomically (temp file and `mv`), writes the build record only
  after the install succeeds, and prunes the crate's other bins that an
  earlier `cargo install` left in `~/.cargo/bin`.
- It then re-resolves main and loops (at most 5 passes) while main moved.

`scripts/deploy-reify-audit-predone-hook.sh` delegates its install to the same
script.

**The build record and its predicate.** `<binary>.build-record` (JSON) names
the commit the binary was built from and the closure pathspecs derived from
`cargo metadata` at build time: for every path package reachable from
reify-audit over normal and build edges (never dev): the whole package
directory when the package has a build script, because a build script may read
any file in its package (tree-sitter-reify's generates the parser from
`grammar.js` and `include!`s `build_support.rs`); otherwise its `Cargo.toml`,
its `src/`, any non-test target outside `src/`, and its package-root
`build.rs`, recorded although absent because cargo adopts one without a
manifest edit. Plus the workspace's `Cargo.toml`, `Cargo.lock`,
`rust-toolchain.toml` (the toolchain pin) and `.cargo/config.toml`. The binary
is current at a commit when
`git diff --name-only <recorded> <commit> -- <pathspecs>` is empty
(`scripts/reify_audit_build_record.py`). Both the installer's skip decision and
the wrapper's guard use this one implementation, the guard through
`reify_audit_record_verdict`, so the hot path pays one `python3` and one
`git diff` and never runs cargo. Recording the pathspecs keeps the set itself
current: a change to the closure set (a new path dependency, a moved crate, a
build script added to a package) edits a manifest, `Cargo.lock` or a
package-root `build.rs`, all of which are already in the recorded set.
Known limits: in a package with no build script, a non-test `include_str!`
(or `include!`, `#[path]`) of a file outside `src/` would be missed; none
exists today (every such `include_str!` in `crates/reify-audit/src` sits in a
`#[cfg(test)]` module). A build script that reads a file outside its own
package directory would be missed too, as would a change of an external tool
it runs: tree-sitter-reify's reads its own package and `OUT_DIR`, and runs the
`tree-sitter` CLI found on `PATH`, whose version no commit records. Cargo
configuration from outside the workspace (`$CARGO_HOME/config.toml`, a parent
directory's `.cargo/`) and the legacy extensionless `rust-toolchain` and
`.cargo/config` names are not recorded either; reify uses neither name today.
The guard uses the record only for a binary that has one. Only the installer writes records, so every `target/release`
consumer keeps the mtime predicate until #6642 lands. An advisory for a
recorded binary carries the verdict line, which names the recorded commit and
the changed paths, in place of mtime and crate epoch.

**Failure.** A failed stage exits 1 and files ONE `escalate_info` per failing
source version through `scripts/reify-audit-reinstall-escalate.py`: subject
`audit`, `infra_issue`, `terminal_state_is_the_bug`, endpoint from the main
checkout's `.mcp.json`. The dedupe key is the newest commit at or before the
failing main that touched the recorded closure (`unrecorded` without a usable
record). A baseline-only landing on a broken main therefore files nothing new,
and a success clears the key. The previously installed binary stays in place.

**Operator surface.** `journalctl --user -u reify-audit-reinstall`;
`~/.cache/reify-audit-install/build.log`, which holds the stage output of the
last run that installed or failed (a run that finds the binary current leaves
it in place); a manual run is `bash scripts/reify-audit-reinstall.sh` from the
main checkout.

### 11.2 The one task-corpus adapter and the `updatedAt`→`done_at` proxy

`crates/reify-audit/src/fused_memory_client.rs::task_metadata_from_wire` is the only mapping from a fused-memory task to the `TaskMetadata` struct in `crates/reify-audit/src/lib.rs`. Both production callers reach it through the binary's live loader: the pre-done wrapper (one `get_task` on `--pre-done`) and the `/audit` skill (one `get_tasks` on a sweep). `--tasks-file` reads already-`TaskMetadata`-shaped test fixtures only.

**The `done_at` derivation.** Fused-memory MCP does NOT currently expose an explicit done-flip timestamp on its task records (probed 2026-05-16; only `updatedAt` is available). P1's orphan-export grace window (see §5 P1) compares `ctx.now - done_at` against 14 days — so without a `done_at` value P1 silently skips every done task and becomes a no-op (this was the reviewer-blocking bug uncovered in task 3731 review cycle 1).

The adapter uses `updatedAt` as a proxy: for tasks with `status=="done"`, `parse_iso8601_to_epoch` parses the ISO-8601 string (`Z`, `±HH:MM`, `±HH`, or no TZ read as UTC; optional fractional seconds) and emits epoch-seconds. For non-done tasks `done_at` is always `None` (P1 skips them by status anyway — see `p1_producer_orphan.rs:79`).

**Precedence and per-row totality** (`done_flip_epoch`, task 7233; pinned by task 9269). An integer epoch-seconds `metadata.done_at` wins. Any other stamp (a string, a float, `null`, `false`, or an absent key) falls back to `updatedAt` for THAT row, and an unparseable or non-string `updatedAt` yields `None` for that row only. A malformed row is degraded, never dropped, and never fails the corpus. If fused-memory ever exposes an explicit done-flip timestamp on the task record, the adapter picks it up automatically and the `updatedAt` fallback becomes unreachable, with no code change.

**Approximation skew.** `updatedAt` is "when the task record was last written," which equals the done-flip time only when nothing further has been written to that task (status, metadata, etc.) after the flip. In practice this is true for most done tasks; the typical skew is hours-to-days, well inside P1's 14-day grace window.

**Follow-up action (upstream fused-memory).** A future enhancement to the fused-memory task store can stamp an explicit `metadata.done_at` field at the moment a task flips to `status=="done"`, reading from the existing `TaskInterceptor` reconciliation event stream. Once that field is exposed by `get_tasks`, `done_flip_epoch` picks it up automatically, and the `updatedAt` fallback can be deleted. Action item logged via memory (`add_memory` category `procedural_knowledge`, keyed "fused-memory done_at proxy"). Track on the Reify side until upstream lands.

#### 11.2.1 One adapter, so no divergence (task 9269)

Until task 9269 a second adapter existed: a jq filter that materialized a `--tasks-file` snapshot for the pre-done wrapper and the `/audit` skill. Tasks 6985, 7236, 7280 and 7233 re-paired the two one case at a time (the ISO-8601 shapes, the per-row failure tier, the `metadata.done_at` precedence), and one latent divergence was still open: the jq filter passed a non-integer stamp through verbatim, so the `--tasks-file` decode rejected the whole file. Task 9269 deleted the jq filter (plans/gap-fill-deliberation-reify-20261016.md §K9-D9), so there is no second path left to diverge from. A non-integer stamp is now just the per-row fallback above.

The pins are the `wire_adapter_*` and `corpus_one_malformed_row_does_not_cost_its_neighbour` unit tests in `crates/reify-audit/src/fused_memory_client.rs`, including the string/float/absent stamp × garbage/non-string `updatedAt` matrix, and the `iso8601_*` parser tests, which pin the instant 1778917144. The corpus test drives `get_tasks`' own envelope decode (`tasks_from_get_tasks_reply`) with a degraded row, an undecodable row and a healthy one, so a decode that aborted on its first bad row would fail it.

**Parser leniency (not a divergence).** `parse_iso8601_to_epoch` also accepts some non-ISO input (text after `Z`, a non-numeric fraction, unpadded or out-of-range fields) and mis-reads a basic-format `±HHMM` offset. Tightening it is follow-up ticket `tkt_0RVBKGK1V4N31Q6T8XV5GEC3B9`.

*History.* Task 6985 compared the two load paths (2026-09-03). Before task 7236 the jq filter's `fromdateiso8601` raised uncaught on an unparseable `updatedAt`, so jq exited with no output, the wrapper took its `exit 125` arm, and one malformed row lost the whole snapshot; task 7236 made the filter total per row. Task 7233 gave the live loader the `metadata.done_at` precedence the filter already had, closing the hazard that the two paths would have disagreed once fused-memory stamped `metadata.done_at`.

## 12. Implementation cost budget

**Total estimate for slice 1 (T-1..T-7, excluding D-1):** ~1 implementation session of 90–150 minutes interactive, OR ~2-3 orchestrated tasks if priority-graded high enough to land in reasonable time under the narrow-lock scheduler (per `feedback_orchestrator_narrow_locks_favor_upfront_design.md`).

| Task | Estimate | Lock scope |
|---|---|---|
| T-1 P5 library | 25–35 min | `crates/reify-audit/src/p5_phantom_done.rs` + tests. Single-crate; narrow-lock-friendly. |
| T-2 P2 library | 20–30 min | `crates/reify-audit/src/p2_consumer_stub.rs` + tests. Single-crate. |
| T-3 P1 library | 30–45 min | `crates/reify-audit/src/p1_producer_orphan.rs` + tests. Needs jcodemunch handle plumbing. Single-crate. |
| T-4 CLI | 15–25 min | `crates/reify-audit/src/bin/reify-audit.rs` + Cargo.toml workspace add. Single-crate. |
| T-5 `/audit` skill | 15–25 min | `.claude/skills/audit/SKILL.md` + `references/*.md`. Outside Cargo; no lock contention. |
| T-6 integration smoke | 20–30 min | `crates/reify-audit/tests/`. Single-crate. |
| T-7 `/review` wiring | 5–10 min | `.claude/skills/review/SKILL.md` (or the dark-factory copy — confirm in implement session). Cross-skill but small. |

Per `feedback_orchestrator_narrow_locks_favor_upfront_design.md`: the slice is structured so every task is single-crate or single-skill-file. The cross-crate concern (D-1 dark-factory hook) is *separate* and not bundled into slice 1. F-infra's implementation itself does not exhibit the failure mode it's designed to detect — every task in T-1..T-7 has a user-observable signal, and T-6/T-7 are the integration-gate leaves that prove the chain end-to-end.

**Priority recommendation:** T-1 (P5) at **high** priority — it addresses the most-witnessed failure mode (6 incidents in 2 weeks). T-2/T-3 at medium. T-4/T-5/T-6/T-7 follow the prereq chain.

## 13. Out of scope for this design

- D-1 itself (dark-factory PR) — scoped only as a queued task that the implement session will file.
- Slice 2: P3 (Type-C), full task-DAG walk, markdown-rendering of `data/audit-runs/`, `--trend` summarisation, cron daemon.
- G (corpus-level reviewer lint) — separate session pair per portfolio.
- Modification to `/prd`, `/review`, `/orchestrate`, or `/unblock` beyond T-7's small read-in.
- gap-register auto-promotion. F-infra deliberately does not write to `gap-register.md` — that stays Phase-3 human-curated.

## 14. Next session: implement

Implement-session hand-off:

> Implement F-infra slice 1 per `docs/architecture-audit/f-infra-design.md`. Ship T-1..T-7 (P5/P2/P1 library + CLI + `/audit` skill + integration smoke + `/review` wiring). Queue D-1 (dark-factory pre-done hook) as a separate deferred task in dark-factory at decomposition time; F-infra slice 1 lands hookless and activates pre-done gating when D-1 follows. Use `/prd` decompose mode on this design doc to generate the task batch (the doc is structured to satisfy G1/G2/G3/G4/G5/META). Expected implement-session length: 90–150 minutes interactive, or ~6–7 orchestrated tasks high-medium priority.
>
> Test plan: seed the three known incidents (may09 task 3242 for P5, a synthetic Type-A producer-orphan from C-04, a synthetic Type-B stub from C-39) and assert the detector flags each at the correct severity. Cross-check that none of the seven existing pre-`/prd` legacy tasks the slice touches gets a false positive.

---

**End of design.** No implementation in this session.
