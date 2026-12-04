# jcodemunch substrate restoration

**Status:** design — decompose-ready. Authored 2026-08-07.
**Type:** repair + evidence-contract PRD extending `docs/prds/reify-audit-p1-jcodemunch-substrate.md`.
**Approach:** B + H (vertical slice + seam contract and two-way boundary tests).

**Code anchors.** Every bare `<name>.py:NNNN` below is **jcodemunch**, not dark-factory, read from
the on-disk `jcodemunch_mcp` package at the versions named inline (1.108.27 / 1.108.54 / 1.108.74)
on **2026-08-07**.
**They are dated evidence from that reading, not live breadcrumbs** — jcodemunch is a third-party
package reify cannot edit and which has no source repo on this host, so a "go change this line"
reading is impossible by construction. Do not re-anchor them: refreshing a dated snapshot destroys
its value as a record (shared /prd skill, `references/author-mode.md` → "Code anchors in PRD prose" → *Never re-anchor a dated snapshot*). To find
the code today, grep the symbol named beside each number in the pinned wheel. The main `16cfb015bc`
in §2 is a **reify** SHA and covers reify-side observations only — never these. The one dark-factory
anchor in this document (D5) is cited by symbol instead.

---

## 1. Goal

`reify-audit`'s four jcodemunch-backed detectors — `P1ProducerOrphan`, `PDeadCode`, `PUntested`,
`PLayerViolation` — are reify's only *unmarked-debt discovery* surface (the PTODO gate inspects only
debt already labelled `TODO`/`FIXME`/`HACK`/`todo!()`/`#[ignore]`). All four have been returning zero
findings behind a single stderr breadcrumb since at least 2026-06-11. This PRD restores the substrate
they need, and — more importantly — replaces the vacuous evidence layer that let the whole chain go
inert without any signal.

**What a user observes when this lands:** `bash scripts/with-jcodemunch-serve.sh reify-audit --pattern P1
--project-root .` completes a real MCP session against a freshly-indexed reify corpus and emits a
well-formed findings array; and if the index is stale or empty, the same command **exits non-zero
naming the drift** instead of printing `0 findings` and exiting 0.

---

## 2. Background — three stacked breakages, all verified 2026-08-07

Against main `16cfb015bc`. Each was reproduced, not inferred.

### 2.1 The serve unit's file is gone
`~/.config/systemd/user/jcodemunch-serve.service` and
`~/.config/systemd/user/default.target.wants/jcodemunch-serve.service` are **both dangling symlinks**
into reaped task worktree `4102`. `systemctl` reports `not-found`; `list-unit-files` reports
`bad enabled`; the journal logs `Failed to open …: No such file or directory` every few minutes.
`docs/architecture-audit/jcodemunch-serve-activation.md:109-122` predicted this exact failure under
"Operator action required"; the step was never performed. That section was later deleted (#6117);
the prediction survives as prose in the activation doc's *Overview*.

### 2.2 The reify index does not exist, and its maintenance was deliberately disabled
A scan of `meta.source_root` across all ~1400 indexes in `~/.code-index` finds **no index for
`/home/leo/src/reify`** and **no `leodearden/*` git-identity index at all**. The 103 reify-path indexes
are `.eval-worktrees/`/`.claude/worktrees/` trees created by per-agent stdio servers; the newest dates
from 2026-05-30. The four legacy git-identity indexes were deleted by hand on 2026-06-11 and reify was
removed from `jcodemunch-watcher.service`'s `--repos` the same day.

> **CORRECTION 2026-08-20 (esc-6107-7; ruled 2026-08-17 during /unblock of #6107).** Both absence claims above were true on 2026-08-07 and are false now — and the
> second was never a fact about the world, only about the store on that date. Measured 2026-08-20
> across all **864** `.db` files in `~/.code-index`: `local-reify-4ae45bbd.db` **exists and is
> populated** (55,890 symbols, 2,761 files, `meta.git_head=b79cecf5`, written 2026-08-17 18:11 by β's
> own acceptance run), and `leodearden-reify.db` **also exists** — a 147,456-byte schema-only husk, 0
> symbols, 0 files, with no `repo`/`source_root`/`git_root` in `meta`. On 2026-08-13 that same file was
> a *populated* 54.2 MB / 56,004-symbol git-identity index **of this checkout** (esc-6108-2). Do not
> re-derive "no such index exists" from this section — see the D1 correction for why the git branch is
> the default. (The "~1400 indexes" figure is also stale; the store holds 864 today.)

### 2.3 The Rust client cannot complete an MCP handshake — and probably never could
`crates/reify-audit/src/jcodemunch_client.rs:769` mints its own session id (`random_hex_32()`) and
`:811` sends it as `mcp-session-id` on **every** POST including `initialize`. Under MCP
streamable-HTTP the *server* assigns the session id in the `initialize` **response**; jcodemunch
rejects an unknown inbound id with HTTP 404. `post()` maps any 4xx to `LoadError::Http` (`:813`), so
`RealJCodemunchOps::new` errors and — per task 4109's contract — the binary fail-softs to
`NoopJCodemunchOps`.

Reproduced deterministically against a transient serve:

| serve version | `mcp` SDK | `initialize` **with** client-minted id | **without** |
|---|---|---|---|
| 1.108.54 (current watcher pin) | 1.29.0 | **404** | 200 |
| **1.108.27** (what the unit pins) | 1.29.0 | **404** | 200 |
| **1.108.27** | **1.27.2** (resolved on 2026-05-30) | **404** | 200 |

The floating-transport hypothesis is ruled out: `jcodemunch-mcp` pins `mcp>=1.10.0,<2.0.0`, but the
era-correct SDK behaves identically. `scripts/smoke-jcodemunch-serve.sh` passes because it performs the
session flow *correctly* (`:68-113`) — it never exercised the Rust client.

### 2.4 Why nothing caught it — the vacuous evidence layer
The prior PRD's capability manifest contains **no binding asserting the Rust client completes a
handshake**. Its live-serve bindings route around the client: `L-SERVE` binds a curl smoke, `L-CLIENT`
binds a static decode of captured fixtures, `L-WIRE` binds a construction-site substitution. The one
binding that would have caught this — `L-SMOKE` — named `scripts/smoke-jcodemunch-audit.sh`, **which
does not exist**; task 4101 shipped `crates/reify-audit/tests/jcodemunch_live.rs` instead, which is
`#[ignore]`-gated (`:227`) *and* graceful-skips on a bare TCP-connect probe (`:155-175`). It is
PASS-shaped whether or not the chain works.

This PRD's central claim: **2.1–2.3 are symptoms; 2.4 is the disease.**

### 2.5 Consumer reality
`PDeadCode`, `PUntested` and `PLayerViolation` have **zero executing consumers** — every reference is
prose in `.claude/skills/audit/`. In ~14 months of `data/audit-runs/` artifacts the four detectors have
produced **zero recorded findings**, and three have never been invoked once. `P1ProducerOrphan` has one
real consumer (the `/audit` default sweep, invoked by dark-factory `/review` Phase 2,
`skills/review/SKILL.md:118`) and has run live exactly once (2026-06-09, 0 findings).

### 2.6 PDEAD's findings are currently ~100% false positives on Rust
A live `get_dead_code_v2` against a 48-file reify-audit index returned 100 findings, **all at
confidence 1.0**, all carrying the identical signal set `['unreachable_file', 'no_callers',
'not_barrel_exported']` — including `bin/reify-audit.rs::main` and **every `#[test]` function**.
`not_barrel_exported` is a JS/TS concept; `unreachable_file` fires for everything because the tool
found no `main.py`. The server says so itself in `framework_warning`. Activating PDEAD as-is would be
strictly worse than zero findings.

---

## 3. Resolved design decisions

**D1 — Index identity is per-path and hardcodeable.** `storage/git_root.py:55-57` derives
`local/<basename>-<sha1(abspath)[:8]>` from the absolute path alone — no git HEAD, no content, no salt.
`/home/leo/src/reify` → **`local/reify-4ae45bbd`**, verified by prediction-then-measurement. reify-audit
derives this rather than hardcoding, with `--jcodemunch-repo` retained as an override.

> **CORRECTION 2026-08-20 (esc-6107-7; ruled 2026-08-17 during /unblock of #6107).** The formula is right; the framing is wrong, and the error was load-bearing.
> `git_root.py:55-57` `_local_repo_name` is the **local-mode namer**, not the identity rule — a separate
> *mode dispatch* decides whether it is ever called. At the pinned 1.108.54 `_configured_identity_mode`
> (`git_root.py:101-111`) reads `git_root_identity`, whose shipped **default is `True`**
> (`config.py:384`), and `load_config()` seeds `_GLOBAL_CONFIG` with `deepcopy(DEFAULTS)`
> (`config.py:660`; project configs likewise at `:1025`), so the `False` fallback at the call site never
> applies. **The default identity for any checkout with a `.git` and a parseable `origin` is therefore
> its GIT identity** — for `/home/leo/src/reify` that is `leodearden/reify`, resolved from `origin`
> alone via `git config --get remote.origin.url` (`git_root.py:256-265`; the `leo-laptop` remote is
> never consulted). The per-path form is the **fallback**, not the primary.
>
> **RULING — reify forces the per-path identity deliberately (escalation option B).** β's
> `scripts/jcodemunch-index-reify.sh` prefixes its invocation with `env JCODEMUNCH_GIT_ROOT_IDENTITY=0`
> (`config.py:36` → `git_root_identity`), which is upstream's own prescribed lever: `index_folder.py`'s
> collision error names it verbatim. So `local/reify-4ae45bbd` is a property reify **maintains at every
> invocation site**, not a fact about jcodemunch — δ's serve and ζ's timer inherit the same obligation,
> and both task records carry it. Measured 2026-08-17 against a clean store: default →
> `leodearden/reify`; under the lever → `local/reify-4ae45bbd`. Identity remains **predicted, never
> discovered** — β's `meta.source_root` probe is a *diagnostic* that sharpens `E_JC_INDEX_MISSING` and is
> forbidden from retargeting the resolved path.
>
> **Two residual hazards, prose-only today.** (1) `JCODEMUNCH_GIT_ROOT_IDENTITY` is deprecated upstream
> ("removed in v2.0", `config.py:796-800`); a pin bump past 2.0 must re-establish the lever or the
> identity silently reverts. `"identity_mode": "local"` is **not** a working substitute at 1.108.54 — the
> key is absent from `CONFIG_TYPES` and discarded silently (`config.py:708`) even though the shipped
> template advertises it (`config.py:1872-1896`); the working config-file lever is
> `"git_root_identity": false` (`config.py:474`). (2) The lever **cannot** move a checkout that already
> has a git-identity index — `resolve_index_identity` returns a pre-existing git identity at
> `git_root.py:174-178` *before* consulting the configured mode. Today's husk is inert only because its
> `git_root` is empty.

**D2 — Freshness is ours to enforce.** `staleness_days: 3` is **inert** for this index (the code takes
a `git_head != HEAD` branch, `get_repo_outline.py:155-175`) and **none of the five detector tools report
freshness at all** — verified tool by tool. `get_dead_code_v2`'s `confidence` is a dead-code score, not
a freshness score. There is no path from "stale" to "reindex" anywhere in the package. A stale index
produces **false orphans** in P1, which is worse than no findings, so reify-audit refuses rather than
degrades.

**D3 — `watch --once` is the single index primitive, used two ways.** A reify-owned timer keeps the
index warm; the audit sweep runs the same primitive before querying, so freshness holds regardless of
whether the timer fired. Measured: full 77.8 s / incremental 24.8 s for 386 `.rs` files at host load
~100; full-repo extrapolation ~5–10 min. Per-path identity is load-bearing here — git-root identity sets
`_merge_with_existing`, which structurally bypasses the incremental branch (`index_folder.py:1745`).

> **CORRECTION 2026-08-20 (esc-6107-7).** This claim was asserted from source reading and flagged
> *unmeasured* in esc-6107-7. It is now **verified at the pinned 1.108.54 — and it is stronger than
> argued**, though the sentence omits the conjunct that makes it true. `index_folder.py:1615-1616` sets
> `_merge_with_existing` whenever the stored `git_root == source_root`, which holds for an ordinary
> whole-repo reindex at the git root — so the flag arms on **every** run, not in an edge case; `:1745`
> then gates the incremental branch on `_merge_with_existing is None`. For a root-level index the merge
> is a semantic no-op (`walk_prefix == ""` carries nothing over, `:405-416`, `:438-444`) — pure penalty.
>
> **The consequence is not "slower" — it is that β's own acceptance signal stops existing.** The
> zero-change early return lives *inside* the incremental branch (`:1752-1760`), so under a git identity
> "an immediate second run reports 0 changed files" is **structurally unreachable**, and ζ's premise that
> a warm index is cheap to keep warm fails with it. That is the decisive argument against accepting the
> git identity. Bypassing incremental is upstream's deliberate *safety* choice (`:1739-1744` — it would
> otherwise mis-attribute carryover files as deleted), so there is no correctness or deletion risk; only
> cost, and the lost signal. Superseding measurement, 2026-08-17 under the lever on the canonical
> checkout: cold full 114 s / 55,890 symbols; immediate re-run 35.6 s; third consecutive run 24.6 s — all
> reporting `jc-changed-files=0`.

**D4 — reify is NOT re-added to `jcodemunch-watcher.service`.** Not primarily for CPU: the repos-poller
parses `git worktree list --porcelain` and **deliberately skips the first entry, the main working copy**
(`watcher.py:952,978,988,994`). `--repos /home/leo/src/reify` would watch 238 linked worktrees and give
**zero coverage of the checkout we care about** — measured cost +60% of a core in polling plus ~71
CPU-minutes of initial indexing, for nothing. The 2026-06-11 identity-collision rationale is separately
*stale* (per-path identity cannot collide), but the conclusion stands on stronger grounds.

> **CORRECTION 2026-08-20 (esc-6107-7).** The parenthetical is **inverted**. Per-path identity indeed
> cannot collide — but per-path is *not* the default (see D1), so the 2026-06-11 identity-collision
> rationale is **live, not stale**. `/home/leo/src/reify/.git` is shared by 227 linked worktrees which
> all read the same `remote.origin.url`, so under the default every one resolves to the same
> `leodearden/reify` with a *different* `git_root`; `index_folder.py:1601-1612` then hard-refuses all but
> the first writer, leaving the rest unindexed while the shared index silently reflects that tree's
> branch rather than main. This is documented production history on this host —
> `~/.config/systemd/user/jcodemunch-watcher.service:23-34` carries
> `Environment=JCODEMUNCH_GIT_ROOT_IDENTITY=0` plus a comment describing exactly this failure, dated
> 2026-06-11. D4's conclusion is unaffected (reify stays out of `--repos`), but it now rests on **both**
> grounds, not the poller one alone.

**D5 — The persistent serve unit is retired.** Port 8901 has exactly one consumer in the world:
`reify-audit`. dark-factory launches jcodemunch as a per-agent **stdio** MCP server
(`mcp_lifecycle.py`'s `JCODEMUNCH_COMMAND` launch contract, injected by `mcp_config_json` as a
`command` block — deliberately unlike its `http` siblings for fused-memory and escalation)
and has zero coupling to 8901. The sweep spawns and tears down its own
serve; `deploy/systemd/jcodemunch-serve.service` and both dangling symlinks are deleted. This
permanently removes the failure class in §2.1.

**D6 — Advisory-severity discipline is inherited unchanged.** The prior PRD §4-d/§5 and task 4115's
re-confirmation stand: PDEAD/PUNTESTED/PLAYER stay `Severity::Low`, opt-in via `--pattern`, log-only,
no auto-filed tasks. This PRD does not revisit that.

**D7 — P1 first, ambitious work second.** Phase 1 delivers the predictable win (a working wire + a
non-vacuous capstone). PDEAD/PUNTESTED activation is gated behind a spike that may fail; failing it is
an acceptable, documented outcome, not a blocker on Phases 1–2.

---

## 4. Contract — the reify-audit ↔ jcodemunch seam (H)

The seam that failed silently. Pinned here so an implementer cannot re-derive it wrongly.

### 4.1 MCP session lifecycle
1. `initialize` POST carries **no** `mcp-session-id` request header.
2. The client reads `Mcp-Session-Id` from the `initialize` **response** headers and stores it.
3. Every subsequent POST (`notifications/initialized`, `tools/call`) carries that stored value.
4. A 4xx on `initialize` is a **hard** seam failure, never a fall-through to `NoopJCodemunchOps`
   without the operator-visible breadcrumb.
5. `notifications/initialized` legitimately returns 202; `initialize` returning 202/empty/`{}` does
   **not** constitute a live seam (this is the hole pending task **#5832** describes — that task's own
   premise, "the handshake succeeds and we accept too much", is falsified by §2.3 and it must be
   re-read before it is worked).

Reference implementation of the correct flow already in-repo: `scripts/smoke-jcodemunch-serve.sh:68-113`.

### 4.2 Repo-identity resolution
`repo_id = "local/" + basename(project_root) + "-" + sha1(abs(project_root))[:8]`, matching
`storage/git_root.py:55-57`. `--jcodemunch-repo` overrides. The legacy default `leodearden/reify` is
removed — no such index exists or should be created (a git-identity index would collide across reify's
239 worktrees and is never GC'd).

> **CORRECTION 2026-08-20 (esc-6107-7).** "No such index exists or should be created" is falsified on
> its first half and mis-stated on its second. A `leodearden/reify` index **does** exist today (an inert
> empty husk; it was a populated 56,004-symbol index on 2026-08-13 — see the §2.2 correction), and it is
> the **default** outcome of any unlevered jcodemunch invocation against this checkout, not an anomaly.
> Removing the legacy default from reify-audit stays correct, but justify it by the **collision hazard**
> — stated accurately in the clause above, and wrongly called stale by D4 — never by an absence claim.
> γ must derive `local/reify-4ae45bbd` **and** every invocation site (β, δ, ζ) must carry
> `JCODEMUNCH_GIT_ROOT_IDENTITY=0` for that derivation to match what is on disk.

### 4.3 Freshness precondition (evaluated before any detector query)
```
index_head  := meta.git_head       from the resolved index
live_head   := git rev-parse HEAD  in project_root
symbol_count:= count of indexed symbols for repo_id

PROCEED   iff index_head == live_head AND symbol_count > 0
REFUSE    otherwise → non-zero exit naming index_head, live_head, symbol_count
```
The `symbol_count > 0` conjunct is not redundant: `delete-index` leaves a schema-only husk that
re-registers as an empty repo, so *presence* of an index proves nothing — an empty index yields zero
findings silently, the mirror image of the staleness failure.

> **CORRECTION 2026-08-20 (esc-6107-7) — the husk is no longer hypothetical, and it also bites at the
> identity layer.** `~/.code-index/leodearden-reify.db` is a live schema-only husk (0 symbols, 0 files,
> no `source_root`) that nonetheless re-registers as `leodearden/reify` reporting `index_present: true,
> loadable: true`, and it regenerates after deletion as an upstream side effect. A gate must therefore key
> on `symbol_count > 0` and freshness, **never** on index presence. Note the husk's emptiness is
> currently load-bearing in reify's favour: because its `git_root` is empty, `_contains_path("")` is
> False and it cannot match a path, so it neither raises `IdentityModeAmbiguous` nor hijacks resolution.
> If it ever acquires a `source_root`/`git_root` it becomes a silent hijack — see the §8 correction.

### 4.4 Indexing invariants
- The nightly/sweep path runs a **bare** `watch --once <project_root>`.
- **`--paths-from` is destructive and must never be used against the production identity.** It
  short-circuits discovery (`index_folder.py:1505-1511`) and every previously-indexed file absent from
  the list is classified deleted and `DELETE`d (`sqlite_store.py:1698`, `:1480-1483`). No warning.
- `--no-ai-summaries` is safe and free: none of the five detector tools read summaries or embeddings;
  their real dependency is the `index.imports` graph.

---

## 5. Boundary-test sketch (H)

The integration-gate task's observable signal. Faces both sides of the seam.

| # | Scenario | Preconditions | Postconditions |
|---|---|---|---|
| B1 | Handshake conformance | serve up, any index | `initialize` sent without a session header; server-assigned id echoed on the next POST; `tools/list` returns jcodemunch's tool set |
| B2 | Handshake rejection is loud | serve up | client sending a self-minted session id observes 404 — pins the §2.3 regression so it cannot silently return |
| B3 | Non-jcodemunch responder rejected | an HTTP server returning `{}`/202 on `initialize` | `RealJCodemunchOps::new` errors; the seam is not declared live (closes #5832's hole) |
| B4 | Stale index refused | index at commit `N-1`, HEAD at `N` | non-zero exit naming both SHAs; **no** findings array emitted |
| B5 | Empty-husk index refused | index exists, `symbol_count == 0` | non-zero exit naming the symbol count |
| B6 | Fresh index proceeds | `watch --once` just run, HEAD unchanged | detector runs to completion over a non-empty symbol set; well-formed findings array (count may legitimately be 0) |
| B7 | Serve unreachable still fail-softs P2/P5 | no serve on 8901 | `--pattern P2,P5` unaffected and exit 0 — preserves task 4109's contract |
| B8 | Capstone does not skip | serve unreachable, capstone invoked | test **FAILS**; it must not print a skip note and return early |

---

## 6. Decomposition plan

Greek labels; task IDs assigned at decompose time. Phase 1 is the vertical slice; **ε** is the
C-as-integration-gate leaf that Phase 1's foundation tasks unlock.

### Phase 1 — make the wire work and prove it

- **α — Fix `JcodemunchClient` MCP session handling.**
  Modules: `crates/reify-audit/src/jcodemunch_client.rs`.
  *Signal:* a test drives a real handshake against a spawned serve and asserts `tools/list` returns
  jcodemunch's tool set (B1); a companion assertion pins that a self-minted session id is rejected (B2).
  Not a mock — mocks are what let §2.3 survive ten weeks.
  *Note:* `fused_memory_client.rs` is a self-described near-clone with the same pattern but **works
  today** against fused-memory. Do not "fix" it blind; changing it is out of scope here.
  *Prereqs:* none.

- **β — `scripts/jcodemunch-index-reify.sh`.**
  Bare `watch --once`, `--no-ai-summaries`, never `--paths-from`; fails non-zero if the resulting
  symbol count is 0.
  *Signal:* running it prints the resolved identity and `N sym` with N>0; an immediate second run
  reports 0 changed files on β's own summary line — a token β derives and owns, not an upstream
  stderr literal that can drift between pins. (The upstream `watch --once` stderr shapes are recorded
  as evidence in the capability manifest's β/`upstream-summary-token` binding, not asserted on here.)
  *Prereqs:* none.

- **γ — Identity resolution + freshness gate in reify-audit.**
  Implements §4.2 and §4.3.
  *Signal:* against a deliberately-stale index, `reify-audit --pattern P1` exits non-zero naming both
  SHAs (B4); against an empty-husk index it exits non-zero naming the symbol count (B5); against a
  fresh index it proceeds (B6). *Prereqs:* none (independent of α).

- **δ — `scripts/with-jcodemunch-serve.sh`.**
  Spawn serve → readiness-poll `/mcp` → run the wrapped command → tear down, trapping on exit.
  *Signal:* `bash scripts/with-jcodemunch-serve.sh reify-audit --pattern P1 --project-root .` emits a
  findings array and leaves nothing listening on 8901. *Prereqs:* α.

- **ε — Non-vacuous live capstone (INTEGRATION GATE).**
  Replaces the graceful skip in `crates/reify-audit/tests/jcodemunch_live.rs`.
  *Signal:* with the serve up and the index fresh, the real binary completes a real MCP session and the
  detector runs to completion over a **non-empty symbol set**, emitting a well-formed findings array
  (B6); with the serve unreachable the test **hard-fails** rather than skipping (B8).
  *Explicitly NOT asserted:* "≥1 P1 finding". P1's one recorded live run produced zero findings, so a
  count assertion is an unvalidated premise — precisely the shape that made `L-SMOKE` vacuous.
  *Prereqs:* α, β, γ, δ.

### Phase 2 — durable freshness and unit hygiene

- **ζ — `deploy/systemd/reify-jcodemunch-index.{service,timer}` + installer.**
  Follows the in-repo precedent `scripts/install-warm-lane-units.sh` (which already installs
  `deploy/systemd/reify-warm-lane-gc.timer` entirely reify-side).
  *Signal:* `systemctl --user list-timers` lists it; after one trigger, the index's `meta.git_head`
  equals main's HEAD. *Prereqs:* β.

- **η — Retire `jcodemunch-serve.service`.**
  Delete `deploy/systemd/jcodemunch-serve.service`, remove both dangling symlinks, update the runbook.
  *Signal:* `systemctl --user list-unit-files | grep jcodemunch-serve` returns nothing and the journal
  stops logging `Failed to open`. *Prereqs:* δ.

### Phase 3 — the ambitious half (may fail; failure is a documented outcome)

- **θ — SPIKE: can `entry_point_patterns` express Rust roots?**
  Determine whether `main.rs`, `lib.rs`, `[[bin]]` targets, `#[test]` and `#[cfg(test)]` can be
  expressed such that `unreachable_file` stops firing universally.
  *Signal:* a committed before/after record — today PDEAD flags `bin/reify-audit.rs::main` and every
  `#[test]` at confidence 1.0; after configuration it does not, **or** the spike documents that the
  heuristic is not configurable enough from outside the tool and ι/κ are cancelled.
  *Prereqs:* α, β, γ.

- **ι — Activate PDEAD.** *Signal:* a hand-reviewed sample of 30 findings contains **zero** instances of
  `main`, `#[test]` or `#[cfg(test)]` symbols being flagged. A checkable negative assertion, not a
  guessed false-positive percentage. *Prereqs:* θ (pass).

- **κ — Activate PUNTESTED.** Same shape as ι; rides the same reachability substrate. *Prereqs:* θ (pass).

- **λ — PLAYER: activate or retire.**
  `.jcodemunch.jsonc`'s own header states a healthy run "returns an empty finding set", so its output is
  indistinguishable from a broken one by construction; and B1–B6 are already hard-gated without
  jcodemunch via `scripts/assert-crate-dag.sh`, invoked from
  `crates/reify-build-utils/tests/crate_dag_assertion.rs` plus per-crate `dag_invariant.rs` tests.
  *Signal:* a committed determination naming the exact class of violation PLAYER catches that
  `assert-crate-dag.sh` cannot — or, if there is none, PLAYER's retirement with the overlap documented.
  *Prereqs:* α, β, γ.

  > **RESOLVED (task 6116): retired** — determination: `docs/notes/jcodemunch-player-determination.md`.

### Phase 4 — docs truth

- **μ — Correct the record.**
  `docs/architecture-audit/jcodemunch-serve-activation.md` status line ("Active", false for ~2 months)
  and its resolved-identifier table (`leodearden-reify`, a DB file that does not exist); the prior PRD's
  stale `:171` row claiming the detectors "degrade to exit 125 when serve is down" (superseded by 4109);
  `.claude/skills/audit/SKILL.md:42-44` serve-prerequisite prose.
  *Signal:* no doc asserts a jcodemunch identifier, unit, or degradation contract that contradicts the
  landed behaviour. *Prereqs:* η.

  > **CORRECTION 2026-08-20 (esc-6107-7) — μ's instruction is defective as written.**
  > `~/.code-index/leodearden-reify.db` **does** exist, so "a DB file that does not exist" is false and a
  > blind purge of that identifier would delete a *true* statement. What μ must actually correct is the
  > claim that `leodearden-reify` is reify's **resolved** identifier: it is the identity jcodemunch
  > resolves by **default**, which reify deliberately overrides to `local/reify-4ae45bbd` at every
  > invocation site. Rewrite the identifier table to say that instead of deleting the identifier. The
  > same defect is mirrored in the capability manifest's μ/`nonexistent-db-claim-removed` binding and its
  > `expect: absent` grep — μ must re-derive that check rather than satisfy it as written.

---

## 7. Cross-PRD relationship (G4)

| Other PRD / repo | Direction | Seam mechanism | Owner | Status |
|---|---|---|---|---|
| `docs/prds/reify-audit-p1-jcodemunch-substrate.md` | repairs | the four detectors + `JCodemunchOps` trait | **this PRD** (evidence layer); prior PRD retains detector design §4-d/§5 | queued (μ corrects its `:171`) |
| `docs/prds/reify-audit-ptodo-detector.md` | sibling | `reify-audit` CLI + `--pattern` dispatch | ptodo PRD | wired, untouched |
| dark-factory `skills/review/` | consumes | `/audit --pattern P1,P2,P5` in `/review` Phase 2 | dark-factory | wired, untouched |
| dark-factory orchestrator | none | uses jcodemunch via **stdio**, not port 8901 | n/a | **no seam** — D5 |

No new cross-repo seam: reify already owns `deploy/systemd/*.timer` and its installer
(`scripts/install-warm-lane-units.sh`), so ζ needs no dark-factory counterpart. This PRD does not
introduce a fourth instance of any known contested-ownership pair.

> **CORRECTION 2026-08-20 (esc-6107-7) — D5's "no seam" holds for port 8901 and fails for
> `~/.code-index`.** dark-factory launches jcodemunch as a per-agent **stdio** MCP server with
> `JCODEMUNCH_ENV = {'JCODEMUNCH_NO_VERSION_HINT': '1'}` (orchestrator `mcp_lifecycle.py`,
> `JCODEMUNCH_COMMAND`/`JCODEMUNCH_ENV`) and **no identity lever**. Every DF agent working in a reify
> warm lane or task worktree therefore resolves in git mode by default, onto `leodearden/reify` — the
> most likely producer of the regenerating husk. There is no port-8901 coupling (D5 is right about
> that), but the two repos **do** share one `~/.code-index` store, and that seam is unmodelled here.
> Reify's own invocation sites are already levered; the dark-factory side is tracked separately.

**Live neighbour:** task **#5830** (in-progress 2026-08-07) touches the same `initialize` path and the
same `cli.rs` mock while de-flaking `default_sweep_survives_unreachable_jcodemunch`. α must land after
or coordinate with it. Task **#5832** (pending) and **#5834** (pending, depends on 5832) sit on the
adjacent response-validation hole — see §4.1 item 5.

---

## 8. Pre-conditions for activating

- `uvx` at `/home/leo/.local/bin/uvx` and network access to PyPI for `jcodemunch-mcp==1.108.54`.
  Note **1.108.27 is no longer on PyPI** (only the git tag survives); the pin moves to 1.108.54 to match
  the watcher.
- `~/.code-index` writable; no `leodearden/reify` git-identity index present (there is none — if one
  ever appears, `resolve_index_identity` raises `IdentityModeAmbiguous`, which is a loud, correct
  failure).

  > **CORRECTION 2026-08-20 (esc-6107-7) — both halves of this pre-condition are wrong, and the second
  > cost task 6107 a cycle.** (1) A `leodearden/reify` index **is** present (an inert empty husk — §2.2
  > correction). (2) **`IdentityModeAmbiguous` is not a safety net here.** It is raised only when a local
  > index *and* a git index **both** match the path (`git_root.py:168-172`). With only a git-identity
  > index on disk, `_existing_git_identity` returns it **silently** at `:174-178`, ahead of the
  > configured mode — which is exactly how β's gate ended up asserting a path nothing would write. Do not
  > rely on a loud upstream failure: β's and γ's own `E_JC_INDEX_*` refusals are the only real guard. The
  > revised pre-condition is — `~/.code-index` writable, **and** no *populated* `leodearden/reify` index
  > present (delete one by hand if it appears; `delete-index` unlinks the file), **and** every jcodemunch
  > invocation carries `JCODEMUNCH_GIT_ROOT_IDENTITY=0`.
- No task in this PRD requires the orchestrator to be stopped.

---

## 9. Out of scope

- **Revisiting advisory severity / auto-filing** for PDEAD/PUNTESTED/PLAYER — settled by prior PRD §5
  and task 4115. D6.
- **Fixing `fused_memory_client.rs`** — same session-id pattern, but it works today against
  fused-memory. Touching it is a separate, evidence-first change.
- **Pruning the ~700 stale indexes in `~/.code-index`** — a real shared tax (every re-index scans all
  752 DBs via `list_repos()`), but it affects all five watched projects and is not reify's to decide
  unilaterally. File separately.
- **Adding the detectors to a hard verify gate.** They stay opt-in. INV-SF-2's corollary is explicit
  that a diagnostic expected on a healthy path must not be Error-severity, and jcodemunch is
  legitimately absent in task worktrees.
- **Re-adding reify to `jcodemunch-watcher.service`** — D4.

---

## 10. Open questions (tactical)

1. **Where does the freshness gate read `meta.git_head` from?** Options: direct read-only `sqlite3` on
   the index DB, or the `get_repo_outline` MCP tool. The MCP route avoids coupling to the on-disk
   schema; the sqlite route avoids a second round-trip and works before the serve is up. **Suggested:**
   MCP, since δ guarantees a serve is running by then. Decide during γ.
2. **Timer cadence for ζ.** Daily is the obvious default; hourly is affordable given the measured ~25 s
   incremental cost. **Suggested:** daily with `Persistent=true`, matching `reify-warm-lane-gc.timer`.
   Decide during ζ.

   > **CORRECTION 2026-08-20 (esc-6107-7).** The ~25 s figure is valid **only under the per-path
   > identity** — under a git identity the incremental branch is bypassed entirely and every tick pays a
   > full reindex (see the D3 correction). Superseding measurement on the canonical checkout, 2026-08-17
   > under the lever: cold 114 s, immediate re-run 35.6 s, third run 24.6 s.
3. **Does ε belong in `tests/infra/` rather than as a `cargo test`?** A `tests/infra/test_*.sh` would
   run under `run_all.sh` on the merge gate but needs its drift-guard registration in
   `tests/infra/run-all-classification.manifest` in the **same diff** (per the overlay's gate-test
   drift-guard rule; the esc-4914-162 precedent). A `cargo test` avoids that but needs an env flag to
   escape `#[ignore]`. Decide during ε.
4. **`max_folder_files: 10000`** currently exceeds reify's 3,829 tracked files with headroom, but if
   crossed, truncation emits a warning into the tool result rather than an error — and that warning
   never reaches the operator on `watch --once`: `sync_folders()` prints only `message`/symbol_count
   and drops `result['warnings']` entirely (watcher.py:919-923), so the truncation is invisible on
   this path. Worth a guard in β? Decide during β. Note: `10000` is host state from
   `~/.code-index/config.jsonc`, not an intrinsic jcodemunch default — the package default is `2000`
   (config.py:284). If that host config is ever reset, reify's tracked files would be truncated with
   no visible signal on `watch --once`.
