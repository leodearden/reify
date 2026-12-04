# Audit Modes

Four invocation modes; the section numbers are kept, so there is no §3. All modes write a per-run JSON artifact; `--format markdown` adds a fenced markdown report on top.

> All argv paths use `$REPO_ROOT/` — see `references/cli-invocation.md` §1 for the pre-flight that resolves it.
>
> `reify-audit` loads the task corpus itself, live from fused-memory, so
> there is no setup step before these argvs. The stderr capture, cleanup and
> optional `--fused-memory-url` live in `references/cli-invocation.md` §2;
> the per-mode argvs below show only what differs between modes.

---

## §1 Default mode (whole-corpus sweep)

**When to use:** Routine periodic sweep — no specific task in mind.

**Argv produced** (stderr captured per `cli-invocation.md` §2):

```bash
reify-audit \
  --runs-db    "$REPO_ROOT/data/orchestrator/runs.db" \
  --project-root "$REPO_ROOT"
```

**Scope object in per-run JSON:**

```json
{ "corpus": "all" }
```

**Detectors run:** every default-sweep detector (`references/severity-routing.md` §0), no `--pattern` restriction.

---

## §2 Spot-check mode (`--task <id>`)

**When to use:** User says `/audit --task 3242` or wants to audit a specific task.

**Argv produced** (stderr captured per `cli-invocation.md` §2):

```bash
reify-audit \
  --task <id> \
  --runs-db    "$REPO_ROOT/data/orchestrator/runs.db" \
  --project-root "$REPO_ROOT"
```

**Pre-flight:** `--task <id>` always shells out, regardless of the target task's status — including `done`. P5 (phantom-done) is the detector that only fires on done tasks, so spot-checking a freshly-completed task to confirm it is not phantom-done is precisely the intended use of this mode. A clean run (0 findings) on a done task is positive evidence that the task is not phantom-done.

(If a "you ran P1/P2 on a done task and got nothing — that's expected" hint is useful context for the user, it belongs in the summary the skill prints *after* findings come back — e.g. a one-line aside appended to the per-run report — NOT in this pre-flight block. Future authors: do not re-introduce a status-conditional CLI-skip here.)

**Scope object in per-run JSON:**

```json
{ "task": "<id>" }
```

**Detectors run:** every default-sweep detector (`references/severity-routing.md` §0), no `--pattern` restriction.

---

## §4 Pattern-restricted mode (`--pattern P1|P2|P5|PTODO|PDSSENTINEL|PDEAD|PUNTESTED|PLAYER|PDIAG|PDOCCOVER|PDCHECK|PCITE|PPRDSTATUS|PLINECITE|POLDCORE`)

**When to use:** User wants to run only one detector, e.g. `/audit --pattern P5`, `/audit --pattern PTODO`, `/audit --pattern PDEAD`, or `/audit --pattern PDOCCOVER`.

**Argv produced** (stderr captured per `cli-invocation.md` §2):

```bash
reify-audit \
  --pattern <P1|P2|P5|PTODO|PDSSENTINEL|PDEAD|PUNTESTED|PLAYER|PDIAG|PDOCCOVER|PDCHECK|PCITE|PPRDSTATUS|PLINECITE|POLDCORE> \
  --runs-db    "$REPO_ROOT/data/orchestrator/runs.db" \
  --project-root "$REPO_ROOT"
```

(`--task <id>` composes with `--pattern` — see §6.)

**Scope object in per-run JSON:**

```json
{ "patterns": ["P1"] }        // or ["P2"] or ["P5"]
{ "patterns": ["PTODO"] }     // TODO-tracking invariant (default-sweep, deterministic)
{ "patterns": ["PDSSENTINEL"] } // ds-sentinel reintroduction guard (default-sweep, deterministic)
{ "patterns": ["PDEAD"] }     // advisory: dead code
{ "patterns": ["PUNTESTED"] } // advisory: untested symbols
{ "patterns": ["PLAYER"] }    // advisory: layer/import-boundary violations
{ "patterns": ["PDIAG"] }     // structural opt-in: codes-mandatory diagnostic ratchet
{ "patterns": ["PDOCCOVER"] } // structural opt-in: registry <-> MCP chunk name drift
{ "patterns": ["PDCHECK"] }   // structural opt-in: dead delivered_checks paths (needs tasks.db)
{ "patterns": ["PCITE"] }     // structural opt-in: phantom capability-manifest cites (Medium only)
{ "patterns": ["PPRDSTATUS"] } // opt-in: PRD status-prose drift (reads the loaded task corpus)
{ "patterns": ["PLINECITE"] } // structural opt-in: hard line cites in source comments (Medium only)
{ "patterns": ["POLDCORE"] }  // opt-in: the old-core hold (reads the loaded task corpus)
```

**Detectors run:** The named detector only.

### PTODO — notes

PTODO (`--pattern PTODO`) is **part of the no-`--pattern` default all-detector sweep** (`references/severity-routing.md` §0) — this section documents its explicit invocation. It is distinct from the opt-in advisory P-* patterns below.

- **Severity:** split by kind since η (#4559), so route each finding by its own `severity` field. The High kinds (`untracked`, `bare-ignore`, `orphaned`, `g-allow-orphaned`) escalate per `references/severity-routing.md` §1; every Medium kind files a deferred follow-up task (§2 PTODO notes).
- **Implementation:** Deterministic grep + read-only sqlite; **no jcodemunch/LLM/MCP**, so unaffected by jcodemunch outages. How its `tasks.db`-backed lanes degrade without the DB: `references/cli-invocation.md` §4.1.
- **Exit code:** the High count, so a PTODO-only run exits non-zero whenever a High kind is present. On main that is the steady state, not a regression (SKILL.md "Default-sweep membership"). The merge gate is the fingerprint ratchet in `tests/infra/test_reify_audit_ptodo.sh`, not this exit code.

### PDSSENTINEL — notes

PDSSENTINEL (`--pattern PDSSENTINEL`) is **part of the no-`--pattern` default all-detector sweep** (`references/severity-routing.md` §0). This section documents its explicit invocation.

- **Severity:** Medium only, so it is exit-neutral: a PDSSENTINEL-only run exits 0 whatever it finds.
- **Scope:** `crates/reify-compiler/src/{entity,functions,traits,expr}.rs` and `crates/reify-compiler/src/conformance/*.rs`, hardcoded in `crates/reify-audit/src/pdssentinel.rs`. A hit is a `dimensionless_scalar()` call within a bounded window after an `UnresolvedType` diagnostic push, with no `// ds-sentinel:allow <reason>` marker in that window.
- **Finding shape:** `task_id` is the offending file's repo path, and the summary reads `ds-sentinel: line <n>: <text>`.
- **Implementation:** tracked-file enumeration plus working-tree reads; no jcodemunch, no task DB.
- **Measured:** 0 findings on main `0bbb9075d3`, 2026-09-23.

### Advisory P-* patterns (PDEAD / PUNTESTED / PLAYER) — notes

These three patterns are **opt-in only** — they are NOT part of the default all-detector sweep (`references/severity-routing.md` §0). They fire only when named explicitly via `--pattern`.

- **Severity:** All three emit Severity Low — log-only, advisory, **never auto-filed** as a follow-up task. See `references/severity-routing.md` for routing details.
- **Serve dependency:** PDEAD, PUNTESTED, and PLAYER all require a serve for the duration of the run. When no serve answers, they degrade to **zero findings** (the fail-soft path P1 takes — NOT exit 125). P2 and PTODO are unaffected; P1 and P5's H2 live-path pass each record themselves unexamined with one run-level Low finding, and P5's other passes still run. One asymmetry to know: because all three are jcodemunch-backed, invoking them alone (`--pattern PDEAD`, `--pattern PDEAD,PUNTESTED`, …) is an all-jcodemunch run set, so a serve that IS reachable but whose index is stale/empty/unreadable hard-exits 125 instead of fail-softing. See `references/cli-invocation.md` §4.1 for both arms, the refusal codes and their remedies.
- **Activation:** Bring a serve up by wrapping the invocation in `scripts/with-jcodemunch-serve.sh`; there is no persistent unit to start. `docs/architecture-audit/jcodemunch-serve-activation.md` remains the identifier and runbook record.

### Structural opt-in patterns (PDIAG / PDOCCOVER / PDCHECK / PCITE / PLINECITE) — notes

These five are **opt-in only**. The first three can emit High findings and the exit code is the High count, so a default-sweep member among them would turn every bare `/audit` run non-zero; PCITE is Medium-only but reads every tracked non-prose file and has a standing residual; PLINECITE is Medium-only but new line cites accrue weekly, so a default-sweep slot would turn every bare run into follow-up traffic. Each fires only when named via `--pattern`. As with PTODO, a finding's kind is its summary prefix (`pdiag-ratchet: …`, `undocumented-name: …`, `delivered-check-unsatisfiable-path: …`).

- **No jcodemunch:** none of the five is jcodemunch-backed, so adding one to a jcodemunch-backed pattern set makes it *mixed*, and a jcodemunch-side problem then fail-softs instead of exiting 125 (`references/cli-invocation.md` §4.1).
- **PDIAG** — the INV-SF-6 codes-mandatory ratchet over code-less `Diagnostic::error`/`Diagnostic::warning` sites, counted per file against `crates/reify-audit/pdiag-baseline.txt`. The High kinds are `pdiag-ratchet` (a file above its baseline count, or new to the baseline), `pdiag-baseline-unreadable` and `pdiag-census-empty`. `pdiag-baseline-stale` is Medium: a count fell below its row, or a row outlived its file's last site. Regenerate with `cargo run -p reify-audit --bin pdiag-baseline-gen`; site remedies are in `docs/notes/diagnostic-severity-policy.md`. The merge gate `tests/infra/test_reify_audit_pdiag.sh` enforces the ratchet independently of this skill. Measured on main `0bbb9075d3`, 2026-09-23: 2 findings, both Medium `pdiag-baseline-stale`, exit 0.
- **PDOCCOVER** — name drift between the builtin `*_NAMES` registries in `crates/reify-compiler/src/units.rs` and the MCP language chunks `crates/reify-mcp/src/tools/chunks/*.md`. Its categories are `undocumented-name`, `fabricated-name`, `stale-baseline-entry`, `stale-allow-entry` and `allow-missing-reason`, all High. A tree it cannot read — no registry census, or no readable chunk — is reported as a single High `census-empty` or `no-chunks` finding instead, never as a clean result. A failed or empty `git ls-files` is neither: PDOCCOVER does not run, and the dispatcher records its run-level High `unexamined` finding (`references/cli-invocation.md` §4.2). The accepted backlog is ledgered in `crates/reify-audit/pdoccover-baseline.txt` — a bare `<name>` row per undocumented name, a `<chunk path>:<name>` row per fabricated name — so a clean tree reports nothing; a ledger row that settles no live debt is a `stale-baseline-entry`. Regenerate with `cargo run -p reify-audit --bin pdoccover-baseline-gen -- --project-root . --write` (shrink-only; `--admit-new` grows it). The merge gate `tests/infra/test_reify_audit_pdoccover.sh` enforces the ratchet independently of this skill.
- **PDCHECK** — `metadata.delivered_checks` grep rows on non-terminal tasks whose pathspec names no tracked path. `delivered-check-unsatisfiable-path` (`expect: present`) is High, because every dependent blocks at `DEP_CAPABILITY_NOT_DELIVERED`. `delivered-check-vacuous-absent-path` (`expect: absent`) is Medium: the check passes while asserting nothing. It reads `<project-root>/.taskmaster/tasks/tasks.db`, or `REIFY_PTODO_TASKS_DB` when set. Without that DB the lane is skipped, so an empty result then means "not checked" (breadcrumb: `references/cli-invocation.md` §4.1). Last full sweep: 0 findings over 755 rows, 2026-09-19 (#7697). #7712 is weighing a standing gate.
- **PCITE** — the corpus is every tracked `docs/prds/**/*.capability-manifest.md`; a cite is a backticked identifier (or `A::B` path, each segment checked) after a line's first free-standing `grep:` (not the tail of `ripgrep:` or `id-grep:`). The oracle is every word of every tracked file outside `docs/` that is not markdown, so prose never vouches for a cite. Kinds: `fabricated-cite` (one per manifest and name, at its first line) and `allow-missing-reason` (a `pcite:allow` marker with no reason; it exempts nothing). Both are **Medium**, so the lane is report-only and exit-neutral. A legitimately external cite (a dark-factory or OCCT symbol) is settled with `<!-- pcite:allow — <reason> -->` on its line. No baseline. Un-backticked prose cites are outside the grammar. Measured on this branch, 2026-09-29: 9 `fabricated-cite`, exit 0.
- **PLINECITE** — hard line cites (`foo.rs:12` and the other lead-ins of PRD §4) in comment-leading lines of the tracked files `plinecite::in_scope` admits: `crates/reify-compiler/stdlib/**.ri` and `crates/<crate>/src/**.rs`, minus `crates/reify-audit/`. Pre-existing cites are ledgered as `<path> :: <cite>` rows in `crates/reify-audit/plinecite-baseline.txt`; regenerate with `cargo run -p reify-audit --bin plinecite-baseline-gen -- --project-root . --write` (shrink-only; `--admit-new` grows it). Kinds: `line-cite` (a cite the ledger lacks, one per file and cite, at its first line), `stale-baseline-entry` (a ledger row no live cite matches), `allow-missing-reason` (a `plinecite:allow` marker with no reason; it exempts nothing) and `scope-empty` (no tracked file in scope: the run's only finding, never a clean result). All **Medium**: report-only and exit-neutral. A deliberate dated cite is settled with `plinecite:allow — <reason>` on its line. Prefix prose (`line N of foo.rs`), line-wrapped and string-literal cites are out of grammar, so a clean run certifies nothing. Rationale, grammar, scope and the dated landing measurement (§5): `docs/prds/reify-audit-stale-line-cite-detector.md`.

### PPRDSTATUS — notes

PPRDSTATUS (`--pattern PPRDSTATUS`) detects PRD status-prose drift: a PRD's own prose asserting a status that the task graph has since contradicted. It is **opt-in only**: its High findings track a standing backlog of PRD prose, and the exit code is the High count. As with PTODO, a finding's kind is its summary prefix, and both kinds are High:

- `stale-status-header:` — every decomposition leaf whose `metadata.prd`, else `metadata.prd_path` (the key the current `/prd` decompose writes), names the PRD is terminal (`done` / `cancelled`), yet the PRD's Status header is live or absent. A leaf tagged with neither key is invisible to the lane, so its PRD's verdict rests on the tagged leaves only. The summary names the stamp to apply: SHIPPED, or WITHDRAWN when every leaf was cancelled.
- `cite-status-contradiction:` — in a PRD whose header is not terminal, a canonical `#NNNN` cite is immediately followed by a status parenthetical (`` #4876 (`deferred`, high) ``) whose class (live, done or cancelled) contradicts the cited task. Dated parentheticals (an ISO date, `as of`, `at freeze`), unknown ids and live-vs-live differences are silent.

- **Scope:** tracked `docs/prds/**.md`, minus `*.capability-manifest.md`. `task_id` is the PRD's repo path, so the lane ignores `--task`.
- **Task source:** the task corpus the fused-memory live loader returns, never `tasks.db`. An unreachable fused-memory therefore exits 125 like every sweep. An empty corpus leaves nothing to check: `--pattern PPRDSTATUS` alone refuses it with exit 125 and no JSON array, while a mixed run prints `reify-audit: PPRDSTATUS skipped — the task corpus is empty; this is NOT a clean bill of health`, and its zero PPRDSTATUS findings mean "not checked" (`references/cli-invocation.md` §4.1).
- **Vocabulary authority:** `.claude/skills/prd/project.md` → "PRD terminal status — closed vocabulary + decompose-close stamp". The detector consumes that list and does not define it. Under its case-insensitive first-token rule, six PRDs were already terminal when the detector landed (2026-09-30), and it is silent on all of them: `v0_6/data-carrying-enums.md`, `v0_6/generic-data-carrying-enums.md`, `v0_6/result-and-fallback.md`, `kernel-seam-contracts.md`, `v0_6/process-dfm-geometry-metrology.md`, and the Title-Case `auto-type-param-resolution.md`.
- **Routing:** one batched escalation per run through `scripts/pprdstatus-escalate.py`, never per finding and never follow-up tasks (`references/severity-routing.md` §2).
- **No jcodemunch:** like the structural lanes above, adding it to a jcodemunch-backed pattern set makes that set *mixed*.

### POLDCORE — notes

POLDCORE (`--pattern POLDCORE`) checks the hold on the old evaluation core: work on the files listed in `docs/notes/old-evaluation-core-hold.toml` is held behind the holder task that list names, by a direct dependency edge on it, unless the task carries `metadata.old_core_release`. It is **opt-in only**: each High awaits a ruling, and the exit code is the High count. As with PTODO, a finding's kind is its summary prefix:

- `hold-missed:` (High) — an open task (not `done` / `cancelled`), not the holder, with no direct edge on the holder and no `old_core_release`, where at least one and at least half of its non-test `metadata.files` are held. `task_id` is the task; the summary names its title, its held files and the k-of-n ratio. A transitive edge is not a hold.
- `hold-missed-registration-only:` (Low, logged only) — the same, when every held file is a `registration_only` entry (lib.rs), which any task adding a reify-eval module lists.
- `holder-state:` (High) — at most one per run, `task_id` the holder, naming every defect: the holder is absent from the corpus, not `pending`, has no `metadata.deferred_watch`, or has `metadata.trigger_met`. Each lets the hold release.
- `hold-list-invalid:` (High) — the list is absent, unreadable, not valid TOML, or breaks an invariant. `task_id` is the list's path, and it is the run's only finding, so a broken list never reads as clean.

- **List:** `docs/notes/old-evaluation-core-hold.toml`, the held files' one home. The rule, and how to hold or release a task: `docs/notes/old-evaluation-core-hold.md`.
- **Task source:** the task corpus the fused-memory live loader returns, never `tasks.db`. An empty corpus refuses a run of it alone with exit 125 and no JSON array; a mixed run prints `reify-audit: POLDCORE skipped — the task corpus is empty; …` instead (`references/cli-invocation.md` §4.1).
- **Not detectable:** a task whose edge was removed without a release. The store records a hold only as the edge itself, so such a task looks like one never held, and it is reported only when it meets the rule.
- **No jcodemunch**, and `--task` is ignored (§6).

---

## §5 Markdown format (`--format markdown`)

**When to use:** User appends `--format markdown` to any other invocation, e.g. `/audit --format markdown`.

**Behaviour:** This flag is consumed by the **skill** (not passed to the CLI). Run the underlying mode normally, then after writing the per-run JSON artifact, render and emit a fenced markdown report to the user.

**Slice-1 rendering rules** (see `references/output-format.md` §4 for full spec):

1. Open with `# /audit run <timestamp>`.
2. Summary line: `N findings (X high, Y medium, Z low)`.
3. One `## High` / `## Medium` / `## Low` section per severity (omit empty sections).
4. Within each section, a markdown table:
   ```
   | task_id | pattern | summary | action_taken |
   |---------|---------|---------|--------------|
   | 3242    | P5      | …       | escalated    |
   ```

Slice-2 deeper rendering (per-finding evidence expansion, links to task URLs) is deferred per design §7 v1 callout.

---

## §6 Mode composition

`--task` and `--pattern` **compose**:

| Combination | Effect |
|---|---|
| `--task <id> --pattern P5` | Spot-check task `<id>`, P5 only; dials jcodemunch for H2, which examines cross-crate tasks only (`--no-jcodemunch` stays offline) |
| `--pattern P1` | Whole-corpus sweep, P1 only |
| `--pattern PTODO` | PTODO only, over the whole tree (Medium; deterministic, no jcodemunch) |
| `--pattern PDEAD` | Whole-corpus sweep, PDEAD advisory only (Low/log) |
| `--task <id> --pattern PDCHECK` | PDCHECK only, checking just task `<id>`'s `delivered_checks` rows (needs `tasks.db`) |
| `--task` with PTODO, PDSSENTINEL, PDIAG or PDOCCOVER | No narrowing: these structural lanes ignore the flag and always sweep the whole tracked tree |
| `--task` with PPRDSTATUS | No narrowing: findings are keyed by PRD path, so every tracked PRD is checked against the whole loaded task corpus |
| `--task` with POLDCORE | No narrowing: the holder's state and the list fault are not per task, so the whole loaded task corpus is checked |
| `--format markdown` | Adds markdown output to **any** of the above |

**`--pre-done` is NOT composable from the skill.** It is reserved exclusively for the dark-factory D-1 pre-done hook (`REIFY_AUDIT_PREDONE_CMD`). The skill never passes `--pre-done` to the CLI. If a user asks to simulate a pre-done check, use `--task <id> --pattern P5 --no-jcodemunch` instead, which runs P5 in periodic-sweep (not blocking) mode and, like the hook, never connects. Without `--no-jcodemunch` the run dials jcodemunch for P5's H2 pass, and a port that accepts but never replies costs the client's HTTP timeout (`HTTP_TIMEOUT_SECS` in `jcodemunch_client.rs`, 60 s) before H2 is skipped.
