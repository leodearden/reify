# Severity Routing

Per-finding action ladder. Apply this logic to each `Finding` in the parsed JSON array, in order of severity (High → Medium → Low), after a successful CLI run. Design foundation: `docs/architecture-audit/f-infra-design.md` §6.

---

## §0 Pattern registry

One row per `reify-audit --pattern` token, the CLI vocabulary defined in `reify_audit::pattern_flag::TOKENS`. The JSON carries `Finding.pattern`, a `reify_audit::Pattern` variant, and this table maps it back to its token. `crates/reify-audit/tests/skill_registration_parity.rs` requires every token in the Token column and every `Pattern` variant in the `Finding.pattern` value(s) column. Put a new variant in its own token's row; the test checks only that some row names it.

| Token | `Finding.pattern` value(s) | Default sweep | `Finding.task_id` carries | Routing notes |
|---|---|---|---|---|
| `P1` | `P1ProducerOrphan`, `P1TaskUnexamined` | yes | task id; empty string for the run-level unexamined finding | §2 P1 template; §2 unexamined-task note |
| `P2` | `P2ConsumerStub` | yes | task id | §2 P2 template |
| `P5` | `P5PhantomDone`, `P5MetadataFilesGitignored`, `P5TestsAssertEmpty`, `P5LivePathStranded`, `P5LivePathUnexamined` | yes | task id; empty string for the run-level unexamined finding | §2 P5 note; §2 unexamined-task note |
| `PTODO` | `PTodo` | yes | repo path for the structural and liveness lanes, which include every High kind; task id for the inverse lane (`task-cites-deleted-path` / `task-cites-renamed-path`) | §2 PTODO |
| `PDSSENTINEL` | `PDsSentinel` | yes | repo path | §2 PDSSENTINEL |
| `PDEAD` | `PDeadCode`, `PDeadCodeUnexamined` | no | the symbol's file path; empty string for the corpus-level unexamined finding | §2 P-* note; §2 corpus-level unexamined note |
| `PUNTESTED` | `PUntested`, `PUntestedUnexamined` | no | the symbol's file path; empty string for the corpus-level unexamined finding | §2 P-* note; §2 corpus-level unexamined note |
| `PLAYER` | `PLayerViolation`, `PLayerViolationUnexamined` | no | the importing path (the violation's `from`: a file, or a crate directory); empty string for the corpus-level unexamined finding | §2 P-* note; §2 corpus-level unexamined note |
| `PDIAG` | `PDiag` | no | repo path: the swept file, or `crates/reify-audit/pdiag-baseline.txt` for baseline/census faults | §2 PDIAG |
| `PDOCCOVER` | `PDocCover` | no | repo path: `crates/reify-compiler/src/units.rs`, `crates/reify-audit/pdoccover-baseline.txt`, or a `crates/reify-mcp/src/tools/chunks/*.md` | §2 PDOCCOVER (batched) |
| `PDCHECK` | `PDeliveredCheckPath` | no | task id: the owning non-terminal task | §2 PDCHECK |
| `PCITE` | `PManifestCite` | no | repo path: a `docs/prds/**/*.capability-manifest.md` | §2 PCITE |
| `PPRDSTATUS` | `PPrdStatus` | no | repo path: the PRD (`docs/prds/**.md`) | §2 PPRDSTATUS (batched) |
| `PLINECITE` | `PLineCite` | no | repo path: the citing file, or `crates/reify-audit/plinecite-baseline.txt` for ledger/scope findings | §2 PLINECITE (grouped per file) |
| `POLDCORE` | `POldCoreHold` | no | task id for hold-missed, hold-missed-registration-only and holder-state (the holder); repo path `docs/notes/old-evaluation-core-hold.toml` for hold-list-invalid | §2 POLDCORE |

---

## §1 Severity table

| Severity | Action | Tool | Parameters |
|----------|--------|------|------------|
| **High** | Escalate (advisory, non-blocking) | `mcp__escalation__escalate_info` | `task_id=<subject>` (see below), `agent_role="audit"`, `category="risk_identified"`, `summary="[<finding.pattern>] <finding.task_id>: <finding.summary>"`, `detail=<json of finding.evidence>`, `terminal_state_is_the_bug=True` |
| **Medium** | File deferred follow-up task (with dedupe), then re-stamp it as a human-owned hold | `mcp__fused-memory__submit_task`, then `mcp__fused-memory__commit_planning` | `planning_mode=True` (synchronous, curator-bypassing); the re-stamp call is under "Re-stamp as a human-owned hold" below; see §2 for title template and metadata |
| **Low** | Log into per-run JSON only | _(none)_ | No side effects; `action_taken: "logged"`. **PDEAD, PUNTESTED, and PLAYER findings are always Low** — they are never escalated, never auto-filed, and never promoted to Medium. **`P1TaskUnexamined`, `P5LivePathUnexamined`, `PDeadCodeUnexamined`, `PUntestedUnexamined` and `PLayerViolationUnexamined` are always Low** too, and likewise never filed or escalated (§2 unexamined-task and corpus-level unexamined notes). **PTODO findings are severity-split by kind (task η, #4559):** a High kind escalates and every other kind files a task. The High kinds are listed once, in `references/modes.md` §4 PTODO notes. See §2 for PTODO title template and per-kind routing. |

### High severity — escalation details

One template serves every pattern:

```python
mcp__escalation__escalate_info(
    task_id=subject,                       # see the subject rule below
    agent_role="audit",
    category="risk_identified",
    summary=f"[{finding.pattern}] {finding.task_id}: {finding.summary}",
    detail=json.dumps(finding.evidence),   # JSON-serialized list of EvidenceRef tagged-enum objects (not bare strings)
    terminal_state_is_the_bug=True,
)
```

**Subject rule:** `subject = finding.task_id` when §0 says that finding carries a task id (P1, P2, P5, PDCHECK, and POLDCORE's `hold-missed` and `holder-state`); otherwise the fixed subject `"audit"`. Every High from PTODO, PDIAG, PDOCCOVER and PPRDSTATUS is path-keyed, and so is POLDCORE's `hold-list-invalid`, so each takes `"audit"`. The two parameters beyond the obvious ones are load-bearing:

- **The subject, not the raw `task_id`:** the escalation server mints the escalation id from `task_id` (`make_id` names its counter files `esc-<task_id>.seq…`), and a repo path cannot mint one. Measured 2026-09-23 against a scratch queue: `make_id('crates/reify-compiler/src/units.rs')` raises `FileNotFoundError`, while `make_id('audit')` mints `esc-audit-1`.
- **`terminal_state_is_the_bug=True`:** without it the server auto-resolves, on arrival, any filing whose task is done or cancelled — and every `P5PhantomDone` is about a done task.

PDOCCOVER and PPRDSTATUS are the batched patterns: one escalation per run, not one per finding (§2).

**Source:** `Finding` struct and `EvidenceRef` enum in `crates/reify-audit/src/model.rs`.

The escalation lands in the same queue `/unblock` drains. The skill is **advisory** here — pre-done blocking is D-1 hook territory. High findings raise visibility without mutating task state.

### Medium severity — follow-up task details

Before calling `submit_task`, perform the **dedupe check** (§3). If the dedupe key already exists in `data/audit-runs/index.json`, skip filing and record `action_taken: "deduped"`.

If no prior entry found:

```python
mcp__fused-memory__submit_task(
    planning_mode=True,          # synchronous, returns task_id directly
    title=<title-from-template>, # see §2
    description=f"Audit finding: {finding.summary}\n\nEvidence: {finding.evidence}",
    metadata={
        "audit_cluster": finding.pattern,        # e.g. "P1", "P2"
        "audit_origin": "<run-timestamp>",       # ISO timestamp of this run
        "parent_task": finding.task_id,          # the offending task
        "policy_ref": "feedback_task_chain_user_observable",
    },
    project_root="/home/leo/src/reify",
)
```

(Note: `planning_mode=True` implies `deferred` status — the tool flips to `deferred` automatically. Do NOT add an explicit `status=` kwarg. See the `submit_task` docstring in `fused-memory/src/fused_memory/server/tools.py`.)

`planning_mode=True` is **synchronous** (curator-bypassing) and returns `task_id` directly — no `resolve_ticket` round trip. This is the same pattern used by `/prd` decompose mode (see `.claude/skills/prd/references/decompose-mode.md` Step 3); the contract is captured in fused-memory entity `feedback_planning_mode_scope`. Tasks are filed as `deferred` (not `pending`), awaiting human triage. The skill does **not** call `set_task_status` to flip them to `pending`.

**Re-stamp as a human-owned hold (every Medium filing, including PTODO non-High kinds).** fused-memory stamps each `planning_mode=True` birth with `metadata.deferral {kind: 'planning'}`, and a `planning` hold older than 24 h reads as a stale planning batch on the dashboard and in the census. A proposal awaiting triage is not a planning batch, so right after the submit returns its `task_id`, re-stamp it:

```python
mcp__fused-memory__commit_planning(
    project_root="/home/leo/src/reify",
    task_ids="<task_id>",
    target_status="deferred",
    deferral={"kind": "until_condition",
              "condition": "awaiting human triage of an audit proposal"},
)
```

**Check the response.** The call names one `task_id`, so the response is that task's own result. (A comma-separated batch nests each result under `results[]`; re-stamp one proposal per call so there is one shape to read.) It is one of three outcomes, and none is retried:

- **Carries `deferral`:** the hold was re-stamped, and `deferral` is the stored record.
- **Carries `error`:** fused-memory refused or failed the re-stamp, and `error_type` or `reason_code` says why.
- **Carries neither:** fused-memory does not record deferrals.

After either of the last two, the proposal stays as submitted; report its `task_id` and what the response said.

**Release.** A human releases a triaged proposal with `set_task_status(status='pending')`: `commit_planning` releases only a `planning` hold, so it refuses an `until_condition` one. Re-stamp only the proposal a submit just returned; every other task keeps the hold it has.

---

## §2 Per-pattern follow-up task title templates

| Pattern | Title template |
|---------|---------------|
| **P1** (producer-orphan) | `Wire <symbol> consumer (P1 orphan introduced by task <id>)` |
| **P2** (consumer-stub) | `Wire <symbol> consumer (P2 stub introduced in task <id>)` |
| **P5** (phantom-done) | _(P5 cannot reach Medium — see note below)_ |
| **PTODO** (TODO-tracking invariant) | `Track TODO marker (PTODO <kind> at <path> in task <id>)` |
| **PDSSENTINEL** (ds-sentinel reintroduction) | `Remove ds-sentinel reintroduction (PDSSENTINEL at <path> line <n>)` |
| **PDIAG** (codes-mandatory ratchet) — Medium `pdiag-baseline-stale` only | `Tighten pdiag baseline row (PDIAG pdiag-baseline-stale at <path>)` |
| **PDOCCOVER** (registry ↔ chunk name drift) | _(High only: batched escalation, no Medium template)_ |
| **PDCHECK** (`delivered_checks` dead path) — Medium `delivered-check-vacuous-absent-path` only | `Repair vacuous delivered_check <check_name> (PDCHECK on task <id>)` |
| **PCITE** (capability-manifest cite) — Medium `fabricated-cite` | `Fix fabricated manifest cite (PCITE fabricated-cite <name> at <path>)` |
| **PPRDSTATUS** (PRD status-prose drift) | _(High only: batched escalation via scripts/pprdstatus-escalate.py, no Medium template)_ |
| **PLINECITE** (hard line cite) — Medium `line-cite` | `De-number line cites in <path> (PLINECITE line-cite)` |
| **POLDCORE** (old-core hold) | _(High only, plus a logged Low: no Medium template)_ |

**P1/P2 templates:** Substitute `<symbol>` with the symbol name from `finding.evidence` (first reference that names the symbol, or fall back to `finding.summary` if not available). Substitute `<id>` with `finding.task_id`.

**Unexamined-task note (`P1TaskUnexamined`, `P5LivePathUnexamined`):** the P1 template applies to `P1ProducerOrphan` only. Each of these findings comes in two forms. The per-task form (a task id in `task_id`) means its detector (P1, or P5's H2 live-path pass) did not fully examine that done task, for one of two reasons. (i) The task's `get_changed_symbols` query failed, so none of the task was examined; the summary names the range and the failure. (ii) `find_references` failed for one or more of the task's symbols. Those symbols were SKIPPED rather than read as having no caller: that reading was the false `P1ProducerOrphan` / `P5LivePathStranded` the skill would auto-file as `Wire <symbol> consumer`. The summary names each skipped symbol, the range and the first failure, and each skipped symbol has one `FileLine` evidence entry. The task's other symbols were examined, so a `P1ProducerOrphan` or `P5LivePathStranded` beside it is genuine and routes normally. Either way a task yields at most one per-task finding per detector. The run-level form (empty `task_id`) means the jcodemunch seam was unavailable from the start of the run — unreachable, handshake refused, or an unusable index — so the detector examined no task at all (the summary names the reason). H2 records it only when the run swept a task H2 would have examined (a cross-crate done task with a commit). Both are always Low and logged, never filed or escalated. The remedy is a re-run once the jcodemunch serve answers, not a `Wire <symbol> consumer` task: there is no symbol to wire. Their presence is what stops such a run from reading as a clean P1 or H2 sweep. `--no-jcodemunch` records neither form: skipping those passes is then declared, not discovered.

**Corpus-level unexamined note (`PDeadCodeUnexamined`, `PUntestedUnexamined`, `PLayerViolationUnexamined`):** each is one Low finding with an empty `task_id`. It means that detector's single jcodemunch query (`get_dead_code_v2`, `get_untested_symbols` or `get_layer_violations`) failed after a successful handshake; the summary names the tool and the failure. It replaces the detector's whole result for the run, so the run carries no `PDeadCode` / `PUntested` / `PLayerViolation` finding beside it. Log it, never file or escalate it; the remedy is a re-run once the serve answers. Unlike P1 and H2, these three record nothing when the seam is unavailable from the start of the run: they then report zero findings with no such record (`references/cli-invocation.md`'s construction-layer contract), so read their silence in such a run alongside its stderr seam breadcrumb.

**Expected volume:** a seam unavailable from the start of the run yields exactly one run-level finding per affected detector — one `P1TaskUnexamined` and one `P5LivePathUnexamined` at most — not one per task. Otherwise, one finding per task whose query failed. P1 queries every done task with a commit that survives its foundation and pending-consumer guards, and H2 every done cross-crate task with a commit, so a serve that stops answering mid-sweep yields one `P1TaskUnexamined` for each remaining P1 task plus one `P5LivePathUnexamined` for each remaining cross-crate task, each with its own stderr breadcrumb. A serve that hangs rather than refuses costs the client's HTTP timeout on every one of those queries. A serve that dies part-way through a task's symbols costs one HTTP timeout for each of that task's remaining `find_references` calls, because the task's other symbols are still examined, but the task still yields one finding. PDEAD, PUNTESTED and PLAYER yield at most one unexamined finding each per run. Read a run of them as ONE event, the serve going away, and re-run once; do not triage them per task.

**P5 severity note:** P5 (phantom-done) findings are **High-only or Low** in the periodic sweep:
- High: verified phantom-done (task status=done + missing metadata evidence).
- Low: Cargo.lock-only change or sibling-absorbed downgrade (CLI classifies these as Low directly).

P5 findings never reach Medium in the periodic sweep context, so no Medium title template is needed for P5. (In the D-1 pre-done hook context P5 findings exit non-zero, but that context does not go through this skill's severity routing.)

**PTODO title template:** Substitute `<kind>` with the violation taxonomy kind from `finding.summary` (e.g. `untracked`, `malformed-cite`, `orphaned`, `bare-ignore`, `unknown-id`, `phantom-tracking`, `task-cites-deleted-path`, `task-cites-renamed-path`). Substitute `<path>` with the primary file path from `finding.evidence`. Substitute `<id>` with `finding.task_id`. For `orphaned` violations include the dead task id in the title: `Track orphaned cite (#<dead> at <path> in task <id>)`.

**PTODO taxonomy note (post-η, task #4559):** PTODO is deterministic (grep + read-only sqlite; no jcodemunch) and runs in the default sweep. Severity is split by kind. The High kinds are listed once, in `references/modes.md` §4 PTODO notes; every other kind is **Medium** → file deferred follow-up task per §1. Per-kind notes:
- High kinds → escalate per the High row above. These emit a non-zero exit code (= High count). That exit code is **not** what gates the merge — the real-tree gate is the severity-blind fingerprint ratchet in `tests/infra/test_reify_audit_ptodo.sh`, which never observes the High count; see SKILL.md §PTODO ("What actually gates verify") and `docs/prds/reify-audit-ptodo-detector.md` §8.4. The structural High kinds fire everywhere; the `tasks.db`-backed ones fire only where tasks.db exists.
- `unknown-id` stays Medium because a DB-sync race (freshly-filed cite not yet in tasks.db) must not raise a High finding.
- `task-cites-renamed-path`: the summary already names the new path, so the follow-up is a repoint of `metadata.files`, not an investigation.

**PDEAD / PUNTESTED / PLAYER severity note:** These three advisory patterns pin `Severity::Low` in the detector implementation and are **never promoted** to Medium or High. Their `…Unexamined` variants are Low too (corpus-level unexamined note above). No Medium title template exists for them — they always route to the Low/logged path (`action_taken: "logged"`) with no follow-up task filed and no escalation triggered. This is intentional: jcodemunch's Rust accuracy is unproven, so these detectors are advisory/log-only pending validation.

**PDSSENTINEL note:** Medium only, so it never escalates. The follow-up's remedy is to resolve the site per `docs/prds/dimensionless-scalar-sentinel-stampout.md`, or to mark a legitimate KEEP with `// ds-sentinel:allow <reason>`. Substitute `<n>` from the summary (`ds-sentinel: line <n>: …`). The dedupe symbol is the path, so every site in one file shares one follow-up.

**PDIAG note:** the High kinds (`pdiag-ratchet` / `pdiag-baseline-unreadable` / `pdiag-census-empty`) escalate per finding under subject `"audit"`. They are the same verdicts the merge gate `tests/infra/test_reify_audit_pdiag.sh` fails on, so a High on main means that gate was bypassed or skipped its ratchet scenario — or, for `pdiag-census-empty`, that the tracked tree holds no swept file. A failed or empty git enumeration is not `pdiag-census-empty`: it is the tree-enumeration unexamined finding below. Medium `pdiag-baseline-stale` files a follow-up whose fix is the regeneration command quoted in its summary.

**Tree-enumeration unexamined note (kind `unexamined`, subject `run`):** one High per selected tree-enumerating detector (PTODO, PDSSENTINEL, PDIAG, PDOCCOVER, PDCHECK, PCITE, PPRDSTATUS, PLINECITE), with that detector's own `pattern` and the `git ls-files` failure in `detail` (`references/cli-invocation.md` §4.2). It is an infrastructure signal, not debt: the detector examined nothing, so the run's silence from it is not a clean result. Re-run inside the git worktree (`--project-root` at a checkout where `git ls-files` lists the tree), and file no task per finding. A run carrying several of them is ONE event.

**PDOCCOVER note:** every PDOCCOVER category is High (the categories are listed in `references/modes.md` §4), and they are escalated **once per run**, not per finding:

- `summary=f"[PDocCover] {N} High findings — {k} undocumented-name, {k} fabricated-name, …"`, counting each category present;
- `detail=json.dumps([{"path": f.task_id, "summary": f.summary} for f in pdoccover_findings])`;
- `task_id="audit"`, with every other §1 parameter unchanged.

Every PDOCCOVER finding then records `action_taken: "escalated"` with that one `escalation_id`. Why batched: the findings are one census settled against one ledger, `crates/reify-audit/pdoccover-baseline.txt`, which the merge gate `tests/infra/test_reify_audit_pdoccover.sh` enforces — so a High on main means that gate was bypassed or skipped its ratchet scenario, and a human makes one decision per run (fix the chunks, or regenerate the ledger), not one per name.

**PDCHECK note:** the High kind (`delivered-check-unsatisfiable-path`) escalates per finding with `task_id=finding.task_id`, the owning live task. The Medium kind (`delivered-check-vacuous-absent-path`) files a follow-up. Take `<check_name>` from the finding's `DeliveredCheck` evidence, which is also its dedupe symbol (§3). Either repair is a `metadata.delivered_checks` edit a human makes; §4 forbids the skill mutating tasks. A run whose stderr carries the `PDCHECK … lane skipped … NOT a clean bill of health` breadcrumb checked nothing, so its empty PDCHECK result is not evidence of health.

**PCITE note:** both kinds are Medium, so PCITE never escalates and never moves the exit code. `fabricated-cite` files a follow-up with the §2 template; take `<name>` and `<path>` from the finding's `FileLine` evidence (`symbol` and `path`; `line` locates the row), never from the summary. The fix is to correct the manifest row, or — when the symbol legitimately lives outside this repo (dark-factory, OCCT) — to add `<!-- pcite:allow — <reason> -->` on that line. `allow-missing-reason` files `Add pcite:allow reason (PCITE allow-missing-reason at <path>:<line>)`, with `<path>` and `<line>` from the same evidence (its `symbol` is null).

**PLINECITE note:** every kind is Medium, so PLINECITE never escalates and never moves the exit code. Per kind:

- `line-cite` — ONE follow-up per citing file: group the run's `line-cite` findings by `finding.task_id` and file the §2 template once per group (`<path>` = `finding.task_id`), listing each cite from its `FileLine` evidence's `symbol`. The fix is to cite the enclosing symbol, after checking that the symbol greps in the target; a deliberate dated cite gets `plinecite:allow — <reason>` on its line. Never re-number: a re-pointed number is reported as new debt.
- `stale-baseline-entry` — ONE follow-up per run, titled `Regenerate PLINECITE ledger`, quoting the shrink-only command `cargo run -p reify-audit --bin plinecite-baseline-gen -- --project-root . --write` (never a stdout redirect into the ledger: the shell truncates it before the generator reads its rows).
- `allow-missing-reason` — one follow-up per finding, `Add plinecite:allow reason (PLINECITE allow-missing-reason at <path>:<line>)`, with `<path>` and `<line>` from its `FileLine` evidence (its `symbol` is null).
- `scope-empty` — the run checked nothing, so its result is not a clean bill of health. File no follow-up; re-run with `--project-root` at the git worktree.

**PPRDSTATUS note:** every PPRDSTATUS finding is High (both kinds are listed in `references/modes.md` §4), and they are raised as **one batched escalation per run** by running the escalation script, never by calling `escalate_info` here:

```bash
"$REPO_ROOT/scripts/pprdstatus-escalate.py" --findings-file "$TMPFILE" \
    --escalation-url http://127.0.0.1:8100/mcp
```

`$TMPFILE` is the captured stderr of this run's `--pattern PPRDSTATUS` invocation (`references/cli-invocation.md` §2), so route before that recipe's cleanup removes it. The script then raises exactly the findings the run artifact records, from the run's one task-corpus load. Pass a run of PPRDSTATUS alone: a mixed run that skipped PPRDSTATUS over an empty corpus still prints a findings array (`references/cli-invocation.md` §4.1), which the script cannot tell from a clean one. Outside the skill, `--reify-audit "$RELEASE_BIN" --project-root /home/leo/src/reify` in place of `--findings-file` makes the script run the detector itself. The script is the single source of that escalation's shape: subject `"audit"`, the finding count, the doc list and the sitting to run. So the skill must NOT also call `escalate_info` per finding, and must NOT rebuild the arguments by hand. It must NOT file follow-up tasks either: adjudication is a human docs-truth sitting (Leo's 2026-08-19 ruling), because each doc needs its own judgement — a still-active PRD whose prose needs correcting, a completed plan that needs a terminal stamp, or a dated snapshot that must not be edited. A filed escalation prints its record as one JSON object on stdout, `{"id", "status", "level", "finding_count"}`, and every PPRDSTATUS finding records `action_taken: "escalated"` with that object's `id`. An empty set prints nothing on stdout and files nothing. The script's exit codes are in its header: exit 0 means a findings array was read; exit 1 means the escalation was not filed; exit 125 means there was no parseable findings array, so nothing was checked or raised, whether the detector failed or refused an empty task corpus. Neither 1 nor 125 is a clean result. The recurring, unattended raise of this family (PPRDSTATUS with PCITE) is not this recipe but `scripts/docs-truth-sweep.py` on a weekly timer, which books one L2 sitting per novel finding set (`docs/notes/docs-truth-sweep.md`).

**POLDCORE note:** each High escalates per finding through the §1 call. For `hold-missed`, Leo rules on the task: hold it with `add_dependency(task, holder)`, or release it with `metadata.old_core_release` (`docs/notes/old-evaluation-core-hold.md`). The skill never adds the edge or writes the release itself (§4). `holder-state` means held work can be released now: the holder is closed, absent, or no longer kept from dispatching. `hold-list-invalid` means nothing was checked; fix the list, then re-run. `hold-missed-registration-only` (Low) is logged only.

---

## §3 Dedupe contract

**Key definition:** `(parent_task_id, audit_cluster, symbol_or_path)`

- `parent_task_id` = `finding.task_id`
- `audit_cluster` = `finding.pattern` (e.g. `"P1"`, `"P2"`, `"P5"`)
- `symbol_or_path` = the primary symbol or file path from `finding.evidence` (first evidence string; use `finding.summary` as fallback)
- For PDCHECK, `symbol_or_path` is the `DeliveredCheck` evidence's `check_name` (always its first evidence entry), so two stale rows on one task stay distinct.
- For PCITE, `symbol_or_path` comes from the `FileLine` evidence (always its only evidence entry): its `symbol` for `fabricated-cite`, and `<path>:<line>` for `allow-missing-reason`, whose `symbol` is null. Keying on the manifest path alone would collide two phantom cites in one manifest.
- For PLINECITE `line-cite`, `symbol_or_path` is `finding.task_id`, the citing file, not the cite in its evidence: that matches the per-file grouping in §2, so one file's cites share one key.

**The key is kind-agnostic:** `audit_cluster` is the PATTERN (`"PTODO"`), not the finding kind, so two PTODO findings on the same task+path collide on one key regardless of kind. No change is needed for the two inverse kinds — `task-cites-deleted-path` and `task-cites-renamed-path` are mutually exclusive by construction (a cited path either resolves to a rename target still tracked at HEAD, or it does not), so they can never both be emitted for the same task+path. Stated here so a future reader does not have to re-derive it.

**Lookup procedure (before filing any medium finding):**

1. Read `data/audit-runs/index.json`. If the file does not exist, treat as empty (`{entries: []}`).
2. Search `entries` for a record matching the key `(parent_task_id, audit_cluster, symbol_or_path)`.
3. **On hit** (prior entry found):
   - Skip `submit_task`.
   - Set `action_taken: "deduped"` in the per-run finding record.
   - Set `prior_finding_id: <found-entry.finding_id>` in the per-run finding record.
4. **On miss** (no prior entry):
   - Call `submit_task` (§1), receive `task_id`.
   - Re-stamp it (§1 "Re-stamp as a human-owned hold"). A failed re-stamp is reported as §1 says but does not unfile the proposal: run the steps below regardless, or the next run files a duplicate.
   - Set `action_taken: "filed"` in the per-run finding record.
   - Set `task_id_filed: <returned-task-id>` in the per-run finding record.
   - Append a new entry to `data/audit-runs/index.json` (see `output-format.md` §3 for the entry schema).

The `index.json` file is **append-only within a run** (entries from prior runs are preserved) and is **rewritten in full** at the end of each run (so the file always reflects the current state of all known dedupe keys).

**Atomic rewrite:** Write the updated contents to `data/audit-runs/index.json.tmp`, then `rename()` over `data/audit-runs/index.json`. Without atomicity, an interrupted rewrite (Ctrl-C, OOM, host crash) leaves a truncated or corrupt `index.json`. The next run would then fail to parse it and silently re-file every duplicate finding — the exact failure dedupe was designed to prevent.

**Recovery from corrupt index:** If `data/audit-runs/index.json` exists but fails to parse (e.g. left truncated by an interrupted atomic rewrite), the skill must **surface the parse error to the user and stop** — do NOT silently treat a parse failure as an empty index. This preserves the user's ability to inspect and manually repair the file rather than losing dedupe history silently.

---

## §4 Do-not-flip-status invariant

The `/audit` skill **never** calls:
- `set_task_status` on any task (not the offending task, not the filed follow-up; releasing a proposal to `pending` is the human's call)
- `mcp__fused-memory__update_task` to alter the offending task's status
- Any operation that transitions a `done` task to `deferred`, `pending`, or `blocked`
- `add_dependency` / `remove_dependency`, or a metadata write, to hold or release a task POLDCORE reports: that is Leo's ruling

The skill is **advisory** in periodic-sweep context:
- **High** findings raise an escalation alert. A human (Leo) decides whether to act.
- **Medium** findings file a new `deferred` task for triage, re-stamped as a human-owned hold (§1). The new task is a proposal, not an instruction.
- **Low** findings are logged only — no follow-up at all.

State-blocking is exclusively D-1 hook territory (non-zero exit from `--pre-done` prevents the orchestrator from marking the task done). Outside the hook context, the skill observes and reports; it does not mutate.

This invariant is intentional: auto-unwinding a `done` task on a phantom-done finding would be a heavier intervention than the design authorizes (design §3, §6).
