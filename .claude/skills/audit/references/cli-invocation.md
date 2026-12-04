# CLI Invocation Contract

How the `/audit` skill shells out to `reify-audit`. This is the first skill in the Reify repo that invokes a Rust CLI as a subprocess — future skills can crib from this pattern.

---

## §1 Binary resolution

**Freshness guard — REQUIRED before preferring the release binary.**

`reify-audit` is absent from `scripts/release-sensitive-crates.txt`, so the merge-gate release pass never rebuilds `target/release/reify-audit`. Without a freshness check the skill silently serves a stale detector that may predate precision fixes. The guard must live in the caller (not inside the binary) because the staleness to catch is precisely a binary that predates any guard.

Source `scripts/reify-audit-freshness.sh` and call `reify_audit_guard` in **REBUILD** mode before selecting the release binary. Rebuild mode calls `cargo build --release -q -p reify-audit` to self-heal the binary; it is cheap and non-blocking for an interactive skill invocation:

```bash
# Resolve repo root — anchor all paths against it.
# Makes /audit safe to invoke from any subdirectory of the worktree.
REPO_ROOT=$(git rev-parse --show-toplevel)

# Load the shared freshness guard library.
source "$REPO_ROOT/scripts/reify-audit-freshness.sh"

# REBUILD mode: if the release binary predates the last crates/reify-audit
# commit, cargo-build it before selecting it. Falls through silently if fresh.
# Use `|| true` so that a failed rebuild (toolchain absent, compile error, etc.)
# degrades to the `cargo run` fallback below rather than aborting the script
# when the invoking context uses `set -e`. A failed rebuild means the guard
# returns 125, but the fallback `cargo run --release --quiet` still works.
RELEASE_BIN="$REPO_ROOT/target/release/reify-audit"
reify_audit_guard "$RELEASE_BIN" rebuild "$REPO_ROOT" || true

# Preferred — release binary (now guaranteed fresh or just rebuilt)
if [ -x "$RELEASE_BIN" ]; then
    REIFY_AUDIT_BIN="$RELEASE_BIN"
else
    # Fallback — build and run (quiet suppresses cargo progress chatter on stdout)
    REIFY_AUDIT_BIN="cargo run --release --quiet -p reify-audit --"
fi
```

**Pre-flight:** Always resolve `REPO_ROOT` first — `--runs-db` and `--project-root` are anchored against it. This makes `/audit` safe to invoke from any subdirectory of the worktree. `reify-audit` loads the task corpus itself, live from fused-memory (`--fused-memory-url`, default `$FUSED_MEMORY_URL` or `http://localhost:8002/mcp`, no trailing slash), so there is nothing to materialize before invoking it.

**Why release?** The binary will be invoked the same way by the dark-factory D-1 pre-done hook (`REIFY_AUDIT_PREDONE_CMD`). Using the release binary in the skill keeps the invocation in parity with how D-1 sees it.

**Debug builds** (`target/debug/reify-audit`) work for ad-hoc iteration but are not the documented canonical path. Do not document or encourage debug-binary invocation in user-facing output.

---

## §2 Bash invocation template

The `reify-audit` binary emits **JSON on stderr** and a human-readable summary on **stdout**. Capture stderr to a tempfile so both streams stay cleanly separated. There is no snapshot step: `reify-audit` loads the task corpus itself from fused-memory (one `get_tasks` on a sweep, one `get_task` on `--pre-done`), through the same adapter the pre-done hook uses.

```bash
TMPFILE=$(mktemp /tmp/reify-audit-XXXXXX.json)
trap 'rm -f "$TMPFILE"' EXIT

$REIFY_AUDIT_BIN \
  [--task <id>] \
  [--pattern P1|P2|P5|PTODO|PDSSENTINEL|PDEAD|PUNTESTED|PLAYER|PDIAG|PDOCCOVER|PDCHECK|PCITE|PPRDSTATUS|PLINECITE|POLDCORE] \
  [--fused-memory-url <url>] \  # default: $FUSED_MEMORY_URL or http://localhost:8002/mcp (no trailing slash)
  [--jcodemunch-url <url>]   \  # default: $JCODEMUNCH_URL or http://127.0.0.1:8901/mcp
  [--jcodemunch-repo <id>]   \  # NO default: derived per-path as local/<basename>-<sha1(abs project_root)[..8]>
  [--jcodemunch-index-dir <path>] \  # freshness-gate index dir: flag > $JCODEMUNCH_INDEX_DIR > $CODE_INDEX_PATH > $HOME/.code-index
  [--no-jcodemunch]          \  # force inert stub (offline/test); P1, P5's H2 and P-* yield nothing, nothing recorded unexamined
  --runs-db    "$REPO_ROOT/data/orchestrator/runs.db" \
  --project-root "$REPO_ROOT" \
  2>"$TMPFILE"

EXIT_CODE=$?

# Parse the JSON findings from the tempfile.
FINDINGS=$(cat "$TMPFILE")

# Clean up (EXIT trap above also covers abnormal exits).
rm -f "$TMPFILE"
```

**Do not "restore" a `--jcodemunch-repo` default.** There is deliberately none.
`reify-audit` derives the per-path identity from `--project-root` — for
`/home/leo/src/reify` that is `local/reify-4ae45bbd` — and the flag is retained
only as an explicit override. Reify **forces** that per-path identity at every
invocation site for a reason this file deliberately does not restate:
`docs/architecture-audit/jcodemunch-serve-activation.md` §"Why the identity is
forced" owns it. Per-path is also what makes the freshness comparison
meaningful — one corpus per tree, so "built at a different commit" means
something. Passing the retired `leodearden/reify` by hand resolves to an empty
husk; with a reachable serve the freshness gate then refuses `E_JC_INDEX_EMPTY`
— exit 125 with no detector run on an all-jcodemunch `--pattern` set, and a
zero-findings fail-soft breadcrumb on a mixed or pattern-less run (§4.1).

The `CODE_INDEX_PATH` rung of `--jcodemunch-index-dir` is load-bearing rather than
decorative: it is jcodemunch's own variable and the one
`scripts/jcodemunch-index-reify.sh` resolves its DB under, so dropping it would
let the gate probe a directory the indexer never writes — reopening on the
DIRECTORY axis exactly the mismatch the derived identity forbids on the IDENTITY
axis.

**Why a tempfile?** The CLI writes the human-readable summary to stdout and the JSON array to stderr in a single run. A tempfile sink for stderr survives multi-line pretty-printed JSON without the LLM needing to parse a mixed stream inline. `mktemp` generates a collision-free name (`XXXXXX` entropy), safer than a `$$`-based name (which reuses the parent shell PID in long-lived shells and risks stale-file cross-contamination across runs). The `trap 'rm -f "$TMPFILE"' EXIT` guard ensures cleanup even on early exit (parse failure, exception, `Ctrl-C`).

**Source:** The JSON-on-stderr convention is documented in `crates/reify-audit/src/bin/reify-audit.rs` lines 29–41 and in the `--help` output:

> `stderr: JSON array of Finding objects`  
> `stdout: human-readable summary`

If you need JSON on stdout (for piping to `jq` in a one-off shell session), redirect: `reify-audit … 2>&1 >/dev/null | jq '.[].severity'`.

---

## §3 Exit-code interpretation

| Exit code | Meaning | Skill action |
|-----------|---------|--------------|
| `0` | No High-severity findings | Parse findings (may still contain Medium/Low); proceed with severity routing |
| `1`–`124`, `126`–`254` | Count of High-severity findings (capped at 254) | Parse findings; route each by severity (§6 in severity-routing.md) |
| `125`* | Ambiguous: infra/setup error **or** exactly 125 High findings | Disambiguate via tempfile parse — see §3.1 |

\* Exit code `125` collides with a literal count of 125 High findings because `high_severity_exit_code` returns `count.min(254)`. The disambiguator in §3.1 resolves the ambiguity without requiring any change to the CLI.

### §3.1 Disambiguating exit code 125

When `exit_code == 125`, the skill **MUST** attempt to parse the tempfile as a JSON array before treating it as an infra error:

- **Parse succeeds** (tempfile contains a valid JSON array): additionally verify that `len(findings) == 125` and every element has `severity == "High"`. If both checks pass, treat as **125 High findings** — route each via `references/severity-routing.md`. This is NOT an infra error. If either check fails (unexpected array length or non-High severity present), the tempfile may contain a JSON array from an unexpected code path — fall through to the infra-error branch.
- **Parse fails or tempfile is empty**: treat as an **infra error** — surface the tempfile contents verbatim to the user and stop.

**Why this works:** The CLI's successful runs always emit a JSON array on stderr (via `serde_json::to_writer_pretty`). Error paths emit human-readable text via `eprintln!` and never produce parseable JSON. A non-empty JSON array on stderr always wins over the `exit_code == 125` infra-error reading.

**Why this is arm (b):** The CLI in task 3672 does NOT remap a literal-125-count to 124 or 126 (that would be arm (a), requiring changes to `crates/reify-audit/src/bin/reify-audit.rs::high_severity_exit_code` — T-4 territory, outside this task's scope). Arm (b) keeps all disambiguation inside the skill: zero coupling to the CLI's exit-code remapping. Future re-evaluation could move to arm (a) if the boundary case appears in practice.

---

## §4 Failure modes

Each failure mode yields exit code 125. The skill should surface the human-readable message from stdout/stderr to the user and stop the run (do not write a per-run JSON artifact for infra errors):

| Failure | Error message pattern | Recovery hint to user |
|---------|-----------------------|-----------------------|
| fused-memory unreachable or erroring | `error connecting to fused-memory at '<url>': …` or `error loading tasks from fused-memory: …` | Check `systemctl --user status fused-memory`, and that `--fused-memory-url` (or `$FUSED_MEMORY_URL`) names the live endpoint, with no trailing slash |
| Unreadable runs.db | `error opening runs-db 'data/orchestrator/runs.db': …` | DB may not exist yet; confirm orchestrator has run at least once |
| Broken stderr serialization | `error serializing findings to JSON (broken stderr?)` | Rare; may indicate a resource limit; retry or report as infra issue |
| Unknown flag or missing value | `error: unknown flag '…'` or `error: --<flag> requires a value` | Bug in skill argv construction — check `references/modes.md` |
| Unusable jcodemunch index (**conditional**) | `E_JC_INDEX_STALE` / `E_JC_INDEX_EMPTY` / `E_JC_INDEX_UNREADABLE`, or a token-less `cannot verify jcodemunch index freshness for …` | Only refuses on an all-jcodemunch `--pattern` set; a mixed or pattern-less run fail-softs instead. Codes, remedies and the two-arm rule: §4.1 |
| Empty task corpus (**conditional**) | `the task corpus is empty and every selected detector needs it; refusing …` | Only refuses when every selected detector needs the corpus (PPRDSTATUS, POLDCORE), as in `--pattern PPRDSTATUS`, `--pattern POLDCORE` or both; a mixed run prints a breadcrumb for each such detector instead (§4.1). Confirm fused-memory actually holds tasks for this `--project-root` |
| Literal 125 High findings (boundary) | tempfile contains a JSON array of 125 Finding objects | NOT an infra error — route as findings per §3.1 disambiguator |

### §4.1 jcodemunch unreachable — fail-soft (NOT an infra error)

**The structural lanes — PTODO, PDSSENTINEL, PDIAG, PDOCCOVER, PDCHECK — are unaffected by jcodemunch outages.** Whether they run in the default sweep or because `--pattern` names them, each uses only deterministic tracked-file enumeration and working-tree reads, plus read-only sqlite for PTODO and PDCHECK. None opens a jcodemunch connection, so none degrades on a down serve. Two of them read `tasks.db` and degrade gracefully without it, with the exit class unchanged:

- PTODO's `tasks.db`-backed lanes (liveness, inverse and G-allow) are skipped together behind one stderr breadcrumb; its structural lane still runs.
- PDCHECK is skipped entirely. Like the jcodemunch breadcrumb below, its breadcrumb precedes the JSON array in the stderr tempfile:
  ```
  reify-audit: PDCHECK delivered_checks dead-path lane skipped — tasks.db absent at '<project-root>/.taskmaster/tasks/tasks.db': …; this is NOT a clean bill of health
  ```
  (`absent` reads `query failed` when the file exists but cannot be queried.) Zero PDCHECK findings behind that line mean "not checked", not "clean". Run from the main checkout, or point `REIFY_PTODO_TASKS_DB` at the DB.

PPRDSTATUS and POLDCORE are unaffected too: neither opens a jcodemunch connection or reads `tasks.db`. Their task source is the task corpus the fused-memory live loader returns, so an empty corpus is their one degraded state, handled with the same two arms as an unusable index. A run whose every selected detector needs the corpus (PPRDSTATUS, POLDCORE, or both) refuses with exit 125 and prints no JSON array (§4 table). In a mixed run the other detectors still run, and each corpus-only detector prints `reify-audit: <TOKEN> skipped — the task corpus is empty; this is NOT a clean bill of health` ahead of the JSON array; zero findings from it behind that line mean "not checked".

See `references/modes.md` §4 notes for detail.

When the jcodemunch MCP server is unreachable (the common case — jcodemunch is not in reify's `.mcp.json` and must be started separately), or something answers at the URL but refuses the MCP handshake, the default sweep, `--pattern P1`, `--pattern P5` and the advisory `--pattern PDEAD|PUNTESTED|PLAYER` do **not** exit 125. (`--pattern P5` attempts the handshake because P5's H2 live-path pass queries jcodemunch; its other passes never do.) Instead:

- Every jcodemunch-backed pass runs on the inert `NoopJCodemunchOps` stub, which answers every query with nothing.
- P1 and P5's H2 pass each record **one** Low run-level unexamined finding — `P1TaskUnexamined` / `P5LivePathUnexamined` with an empty `task_id` — whose summary carries the reason, so their silence is never read as a clean result. H2's is recorded only when the run sweeps a task H2 would have queried jcodemunch for: a done task whose `metadata.files` span two or more `crates/<name>/` roots and which has a provenance commit (`h2_range` in `p5_phantom_done.rs`). A sweep, or a `--task` spot-check, holding no such task records none, since its zero H2 findings are clean either way. The advisory P-* patterns (PDEAD, PUNTESTED, PLAYER) degrade to **zero findings** with no such record.
- Every pass that does not query jcodemunch — P2 (consumer-stub), P5's other passes (phantom-done, gitignored metadata, tests-assert-empty) and the structural lanes above — **still runs** and produces normal findings.
- One breadcrumb line appears on stderr before the JSON array, naming the cause and the selected jcodemunch-backed detectors. Its label says which failure it was — nothing answered, versus an answer that is not a live MCP serve (a 4xx/5xx status, or a body that is not an MCP `InitializeResult`):
  ```
  reify-audit: jcodemunch unreachable at 'http://127.0.0.1:8901/mcp': … — P1, P5 ran without jcodemunch; every other selected detector still runs (pass --no-jcodemunch to skip them deliberately)
  reify-audit: jcodemunch handshake refused at 'http://127.0.0.1:8901/mcp': … — P1, P5 ran without jcodemunch; every other selected detector still runs (pass --no-jcodemunch to skip them deliberately)
  ```
  The first means start a serve; the second means check what is listening on that port.

**This breadcrumb is NOT exit 125** — the exit code is determined by findings severity (0 = none, 1+ = findings), same as a normal run. The §3.1 disambiguator applies normally. The freshness gate below does **not** fire on this path: with no serve there is no corpus to be misled by, so there is nothing to refuse.

#### The other arm: serve reachable, index not usable

After a **successful** handshake, a freshness gate probes the index for this checkout before any detector runs. The outcome splits on what `--pattern` selected:

- An **all-jcodemunch** pattern set — any comma set drawn only from `P1`, `PDEAD`, `PUNTESTED`, `PLAYER` — **hard-exits 125** with the refusal on stderr (carrying a marker token in three of the four cases tabulated below). Nothing in the run set could have survived a refusal, so nothing is salvaged.
- A **mixed or pattern-less** run — including any set that selects `P5`, whose other passes never read the index — fail-softs exactly as the unreachable-serve path does: the jcodemunch-backed passes run on the inert stub, P1 and P5's H2 pass each record one run-level unexamined finding, PDEAD/PUNTESTED/PLAYER yield zero findings, every other selected detector still runs, and the findings array is still emitted. The breadcrumb and the unexamined findings' summaries repeat the refusal message verbatim, so a run that would have carried a marker token on the hard arm carries the same one here — and the token-less HEAD case below stays token-less on both arms.

The refusal returns **before any findings array is serialized**, so it emits no parseable JSON. That is precisely what lets the existing §3.1 disambiguator classify it correctly: the tempfile does not parse as a JSON array, so it is routed as an infra error rather than as 125 High findings. §3.1 needs no change for this — do not edit it.

**Codes and remedies.** These are emitted by `reify-audit` itself and fire on **any** run, not only a `--pre-done` flip:

| stderr carries | rc | meaning | remedy |
|---|---|---|---|
| `E_JC_INDEX_STALE` | 125 | the index was built at a different commit than the working tree | re-index this checkout: `scripts/jcodemunch-index-reify.sh` (it forces `JCODEMUNCH_GIT_ROOT_IDENTITY=0`), or pass `--no-jcodemunch` |
| `E_JC_INDEX_EMPTY` | 125 | the index carries no symbols, or does not exist at all | same as above |
| `E_JC_INDEX_UNREADABLE` | 125 | the index file **exists** but could not be read — corrupt, permissions, WAL, or a jcodemunch schema change | repair or remove the file, *then* re-index. Deliberately a separate remedy: sending an operator to rebuild an intact corpus stuck behind a permissions fault costs a full re-index to learn nothing |
| **no token** — the message reads `cannot verify jcodemunch index freshness for <repo-id> — …` | 125 | HEAD could not be read, so freshness could not be established either way. **Nothing has been learned about the index** | fix the **git** invocation, not the index: confirm `--project-root` is a readable checkout where `git rev-parse HEAD` succeeds. Re-indexing is wasted work here — the corpus was never implicated |

**The marker token is not exhaustive, and that is deliberate.** The fourth row is token-less by design: `enforce_index_freshness` (`crates/reify-audit/src/bin/reify-audit.rs`) writes that message to be *distinct* from every marker token precisely because neither staleness nor emptiness nor unreadability of the index has been established, and mislabelling it as one of them would send an operator to re-index over what is actually a git fault. So the token, **when present**, is the discriminator — but a 125 whose message names freshness and carries no token is this case, not an undocumented fourth code.

**Escape hatch:** pass `--no-jcodemunch` to force the inert stub without connecting, silencing the breadcrumb. It is a declared scope reduction (the per-run artifact records the argv), so it records **no** unexamined finding. It is how to run P5 without H2 — `--pattern P5` alone now connects — and how to run P2/P5 sweeps where P1 and the advisory P-* patterns are intentionally skipped. Connecting has a latency cost: a refused connection fails fast, but a port that accepts and never replies costs the client's HTTP timeout (`HTTP_TIMEOUT_SECS` in `jcodemunch_client.rs`, 60 s) before the run falls back. So a `--pattern P5` or `--task <id> --pattern P5` spot-check that must stay quick should pass `--no-jcodemunch`. `--pre-done` never connects.

**Serve prerequisite:** For P1, P5's H2 pass and the advisory P-* patterns (PDEAD/PUNTESTED/PLAYER) to produce **real** findings, a serve must be answering at the configured URL for the duration of the run. There is no persistent systemd unit and no `systemctl` query to run — wrap the invocation instead:

```bash
scripts/with-jcodemunch-serve.sh -- $REIFY_AUDIT_BIN --pattern P1 --project-root "$REPO_ROOT" …
```

The wrapper spawns a serve, readiness-polls it (an **identity** check, not a bare TCP connect), runs the wrapped command with `JCODEMUNCH_URL` exported, and tears the serve down on every exit path. The check that matters is therefore whether the wrapper reached readiness, not what `systemctl` thinks: when it does not, it says why with a greppable marker — `E_JC_SERVE_PORT_BUSY`, `E_JC_SERVE_SPAWN_FAILED`, `E_JC_SERVE_NOT_READY`, `E_JC_SERVE_LEAKED`. That script's header is the single source of truth for those markers and for the pinned jcodemunch version.

jcodemunch is still not listed in reify's `.mcp.json`, so it must be brought up out-of-band before a live P1 or P-* sweep — the wrapper is how. For serve operational identifiers see `docs/architecture-audit/jcodemunch-serve-activation.md`.

**Trailing-slash gotcha:** use `/mcp` as the endpoint path, **not** `/mcp/` — the trailing slash triggers a 307 redirect that drops the `mcp-session-id` header, causing the connection to fail silently. The default `http://127.0.0.1:8901/mcp` is correct; do not add a trailing slash when overriding via `--jcodemunch-url`.

### §4.2 Tree enumeration failed — one run-level High per tree lane (NOT exit 125)

The tree-enumerating detectors — PTODO, PDSSENTINEL, PDIAG, PDOCCOVER, PDCHECK, PCITE, PPRDSTATUS and PLINECITE — read the tracked tree the dispatcher enumerates once per run with `git ls-files`. When that fails (e.g. `--project-root` is not a git worktree) or lists nothing, no such detector runs. Instead each one the run selected records **one High run-level finding**: `kind` `unexamined`, `subject` `run`, the detector's own `pattern`, and the cause in `detail`. The run still emits its findings array and exits with the High count (§3), so it is never read as a clean sweep. PPRDSTATUS, the one tree lane that also needs the task corpus, records none when an empty corpus already skipped it (§4.1). The baseline generators (`ptodo-`, `pdiag-`, `pdoccover-` and `plinecite-baseline-gen`) exit 3 with nothing on stdout on the same failure.

---

## §5 Worked examples

### Clean run (0 findings)

```
$ reify-audit --project-root "$REPO_ROOT" 2>/tmp/out.json; echo "exit=$?"
reify-audit: 0 findings.
exit=0

$ cat /tmp/out.json
[]
```

Skill behaviour: parse empty array, write per-run JSON with `findings: []`, report "0 findings" to user.

### High-severity run (1 High + 1 Medium for one task)

```
$ reify-audit --task 3242 2>/tmp/out.json; echo "exit=$?"
reify-audit: 2 finding(s):
  [High] P5PhantomDone task=3242: metadata.files mismatch / commit not reachable from main
  [Medium] P5MetadataFilesGitignored task=3242: metadata.files contains gitignored entry — strip per project_steward_metadata_files_gitignore_falsepositive.md
exit=1

$ cat /tmp/out.json
[
  {
    "pattern": "P5PhantomDone",
    "severity": "High",
    "task_id": "3242",
    "summary": "metadata.files mismatch / commit not reachable from main",
    "evidence": [{"MetadataFiles": {"entries": ["crates/reify-x/src/never_landed.rs"]}}]
  },
  {
    "pattern": "P5MetadataFilesGitignored",
    "severity": "Medium",
    "task_id": "3242",
    "summary": "metadata.files contains gitignored entry — strip per project_steward_metadata_files_gitignore_falsepositive.md",
    "evidence": [{"MetadataFiles": {"entries": ["target/debug/generated.rs"]}}]
  }
]
```

Skill behaviour: exit code 1 (the exit code counts **High** findings only, so a
Medium alongside does not raise it); parse 2 findings; route each by severity
per `references/severity-routing.md`; write per-run JSON with the action taken
for each.

**At most one `P5PhantomDone` per task id.** `check_task` calls `check_one`
exactly once per task and `check_one` returns `Option<Finding>`, so the
phantom-done corroboration legs are mutually exclusive — you will never see two
`P5PhantomDone` rows for the same `task_id` in one run. A task CAN carry a
`P5PhantomDone` plus one of the independent per-task passes
(`P5MetadataFilesGitignored`, `P5TestsAssertEmpty`, `P5LivePathStranded`,
`P5LivePathUnexamined`), which is the multi-finding shape above. Two `P5PhantomDone` rows in one run always
mean two distinct task ids.

### `--pre-done` landing gate (the D-1 hook path)

`reify-audit --task <id> --pre-done` is a DIFFERENT check from the sweep above,
not a scoped version of it. The hook fires at fused-memory
`task_interceptor.py` step "2d" — BEFORE the status write — and its command
template substitutes only `{id}` (no env injection, no stdin). So the
subprocess sees the pre-transition status and no persisted `done_provenance`,
and must corroborate landing from `task_id` + `metadata.files` alone.

**Refusal condition:** a declared, non-gitignored `metadata.files` entry that
is neither tracked on `main` nor covered by a task-referencing commit's own
delta (`<commit>^1..<commit>`).

**Never refuses:**
- empty `metadata.files`, or a list consisting solely of gitignored entries
  (nothing corroboratable — research/ops/escalation tasks must flip freely);
- every declared entry tracked on `main` (the healthy flip);
- an entry DELETED or renamed away by the task's own landing commit (only that
  commit's own delta can show a removal). The rename half depends on the seam
  running `git diff --name-only --no-renames`: with git's default detection on,
  a rename lists only the destination path and an entry declaring the
  pre-rename path would be refused for work that did land.

The emitted summary, verbatim from `check_pre_done_landing`:

```
pre-done gate: 1 declared metadata.files entry is neither tracked on main nor covered by a task-referencing commit's own delta — refusing the done-flip for task 63451
```

(`entries are` for a plural count.) Exit code is the High count, so a refusal
exits non-zero and the transition is refused.

**Break-glass:** `REIFY_AUDIT_PREDONE_WARN_ONLY=1` downgrades that refusal to
`Low`, making the gate advisory (exit 0). The finding is still emitted, with
`[warn-only] ` prefixed to the summary above. Default is ARMED. It is scoped to
this finding only — a sweep `High` is unaffected by it. Two limits before you
rely on it: setting it requires editing the fused-memory systemd unit and
restarting fused-memory (the same red-tier restart it exists to avoid), and on
the LIVE hook path it makes the gate silent rather than advisory, because
dark-factory's `pre_done_hook.py` surfaces the subprocess's captured stderr only
on a non-zero exit. Rollout sequence:
`docs/architecture-audit/f-infra-design.md` §11.1.4. (The freshness guard's own
rc-0 advisory escapes that silence by ALSO going to the journal and a sentinel
file — see the table below. `REIFY_AUDIT_PREDONE_WARN_ONLY`'s downgraded
finding does not; it is still stderr-only.)

**A blocked done-flip is not always a finding.** Since task 7139 the predone
wrapper's BINARY FRESHNESS guard no longer blocks on staleness. If you are
triaging a REFUSED flip, both refusals exit 125 and are told apart only by
their token — check these before reading anything into `metadata.files` or
`done_provenance`:

| stderr carries | rc | meaning |
|---|---|---|
| `E_AUDIT_BIN_STALE` | 125 | the installed `reify-audit` predates `crates/reify-audit` AND an operator armed `REIFY_AUDIT_FRESHNESS_STRICT=1`, so the guard refuses instead of falling open. Unset it, or reinstall. |
| `E_AUDIT_BIN_MISSING` | 125 | there is no runnable `reify-audit` at `$REIFY_AUDIT_BIN` at all — nothing to fall open onto. Reinstall. |

**Not every rc 125 here is a binary-freshness refusal.** `reify-audit`'s own
`E_JC_INDEX_*` index refusals share rc 125 with the rows above by collision, not
by kinship: they gate the **jcodemunch index**, not the predone wrapper's binary
freshness, and they fire on **any** run rather than only a predone flip. They are
tabulated with their remedies in §4.1, beside the fail-soft arm they contrast
with. Nothing in the `E_AUDIT_BIN_*` / `E_AUDIT_GUARD_BAD_MODE` story above
applies to them.

**The stale-but-runnable case does not block, and you will not see it on
stderr.** A stale binary the wrapper can still execute produces an
`E_AUDIT_BIN_STALE` advisory at **rc 0**: nothing is refused, and per the
paragraph above `pre_done_hook.py` discards captured stderr on a zero exit, so
that advisory never reaches the MCP caller. Do not go looking for it there.
Where it IS observable:

- `journalctl --user -t reify-audit-predone` — the wrapper also emits the
  advisory via `logger`, and its parent is `fused-memory.service`;
- the one-line sentinel file `${TMPDIR:-/tmp}/reify-audit-predone-advisory.$(id -u)`
  (override: `REIFY_AUDIT_ADVISORY_SENTINEL`). Truncate-written on every
  advisory, never written when the binary is fresh — so its **presence** means
  the fleet is running a stale detector and its **mtime** says since when;
- stderr, when you invoke `scripts/reify-audit-predone-wrapper.sh` directly, or
  under `scripts/deploy-reify-audit-predone-hook.sh`'s step-6 probe (which
  treats the advisory as fatal regardless of rc).

Fix either way: `bash scripts/reify-audit-reinstall.sh` from the main checkout. It
also runs by itself whenever main advances, launched by `hooks/reference-transaction`;
a bare `cargo install` leaves the binary's build record stale
(docs/architecture-audit/f-infra-design.md §11.1.6).

A fourth token, `E_AUDIT_GUARD_BAD_MODE`, means a CALLER passed
`reify_audit_guard` a mode string it does not know (a typo at a call site). The
call is then treated as `warn-open`, so it never blocks — fix the call site.

None of these tokens is an audit finding, and none is about task records. This
matters because the outage that motivated 7139 produced three escalations
(esc-7042-2, esc-6315-2, esc-6120-5) that all misattributed it to stale
`metadata.files` or the `done_provenance` ancestor check. A real P5 refusal
exits with the High COUNT and says `pre-done gate:` — an infrastructure
refusal exits `125` and leads with one of the tokens above.

`REIFY_AUDIT_FRESHNESS_STRICT` and `REIFY_AUDIT_PREDONE_WARN_ONLY` gate
DIFFERENT things and are not substitutes: the former is binary-freshness
policy (fall open vs refuse), the latter is a FINDING's severity
(`High` → advisory `Low`). Neither affects the other.

**Never refuses on incomplete evidence.** Every git leg fail-safes to
`false`/empty, which on this path would converge on a blocking `High`, so four
guards downgrade to an advisory `Low` (exit 0) instead, prefixing
`[advisory — <reason>] ` to the summary:
- `git degraded: MAIN_BASE did not resolve` — the one-fork probe
  (`git merge-base --is-ancestor main main`) failed, so "absent from main" is
  the fail-safe default rather than an observation;
- `git degraded: ls-tree errored for declared entry <path>` — the presence
  check for that entry did not run, so its `false` is an unanswered question
  rather than evidence of absence (the whole-repo probe above cannot see a
  per-call failure like an unreadable pack or fd exhaustion);
- `git degraded: log --grep errored, so no rescue candidate was inspected` —
  the rescue search itself failed, so an empty candidate list is not evidence
  that no commit references the task;
- `incomplete: sibling scan hit PRE_DONE_SIBLING_SCAN_CAP…` — the
  task-referencing-commit scan was truncated at 50, so the corroborating commit
  may simply be one that was never inspected (a `reify-audit:` breadcrumb is
  also written to stderr).

A recorded git failure outranks truncation as the reported reason. Note the
per-sibling delta seams (`changed_paths_in_commit` / `diff_changed_paths` /
`is_ancestor`) still fail-safe silently — see the "Known residual" note on
`check_pre_done_landing`.

Read an `[advisory` prefix as "the gate could not decide", NOT as "this task is
phantom-done at low confidence".

Note the SWEEP deliberately still emits nothing for a provenance-less `done`
task (guard A1) — that is what keeps the 4075/4464 false-positive storm closed.
The two modes diverge on purpose.

### 125 legitimate High findings (boundary collision)

```
$ reify-audit --project-root "$REPO_ROOT" 2>/tmp/out.json; echo "exit=$?"
reify-audit: 125 finding(s):
  [High] P1OrphanExport task=3100: exported symbol has no downstream consumer
  … (124 more High findings)
exit=125

$ jq 'length' /tmp/out.json
125
```

Skill behaviour: `exit_code == 125` triggers the disambiguator (§3.1): skill parses `/tmp/out.json`, sees a JSON array of 125 Finding objects — parse succeeds. Classifies as **125 High findings** (not infra error), routes each via `references/severity-routing.md`.

### Infrastructure error (exit 125)

```
$ reify-audit --project-root "$REPO_ROOT" 2>/tmp/out.json; echo "exit=$?"
reify-audit: error connecting to fused-memory at 'http://localhost:8002/mcp': MCP HTTP error: POST http://localhost:8002/mcp: … Connection refused (os error 111)
exit=125
```

Skill behaviour: `exit_code == 125` triggers the disambiguator (§3.1): skill attempts to parse `/tmp/out.json` as a JSON array. The tempfile does not parse as a JSON array (it is human-readable text), so the disambiguator confirms infra error. Surface the error message to the user; stop — do NOT write a per-run JSON artifact.
