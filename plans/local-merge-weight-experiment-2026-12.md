# Local merge-verify weight experiment: `verify_cgroup_cpu_weight_merge` 100 → 300

2026-12-03. Reify task 8827. This is a read-only study and a pre-registration. Nothing here changed a weight, a
yaml key, a slice property or a service, and nothing here calls `reload_config`. The toggle is Leo's decision
(§Decision).

Sources are tagged: **[ledger]** the workstation verify ledger, read with `scripts/verify-ledger.py phase-report`;
**[runs.db]** reify's `data/orchestrator/runs.db`, opened read-only (`immutable=1`); **[live]** a read of this
host's cgroup tree; **[7112]** dark-factory `plans/7112-verify-scope-weight-share/REPORT.md` (2026-11-19);
**[task]** the 8827 task text (2026-10-13). A cause no measurement here establishes is on a line marked
*Hypothesis:*.

## 0. What changed since the task was written (2026-10-13)

The lever, the yaml key and the intent are unchanged: favour LOCAL merge verify by raising reify's merge-scope
`cpu.weight`, and measure it with #7424's ledger. Four premises have moved. Each gets the nearest achievable
substitute.

1. **No per-phase data exists for W36-W40.** The ledger's first record is 2026-10-14T13:32Z. W40 ended
   2026-10-04. Deliverable (1), "explain the W36-W40 rise from #7424's per-phase data", cannot be met as written.
   §1 substitutes a phase decomposition of the ledger era (W42-W49) and a composition check of W36-W40 from
   runs.db.
2. **The weight now divides only reify's own slice.** The task assumed every `orchestrator-<project>.service`
   competes at 100 in `app.slice`, so 300 would outrank other projects. DF 3394 (slice topology, merged
   2026-11-19 00:23Z) and DF 9985 (unit reinstall, closed 2026-11-22T13:29Z) moved each project into its own
   slice. Live read, 2026-12-03T15:51Z [live], under
   `/sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/df.slice`:

   | cgroup | `cpu.weight` | contents at read time |
   |---|---|---|
   | `df-reify.slice` and 9 sibling `df-<project>.slice` | 100 each | one per project |
   | `df-reify.slice/orchestrator-reify.service` | 100 | the daemon and its ungoverned agents, 71 processes |
   | `df-reify.slice/df-reify-governed.slice` | 100 | 0 processes (agent CPU governance is off, Leo 2026-10-13, esc-7424-14) |
   | `df-reify.slice/df-verify-reify-…-6baeb0a1a774.scope` | 100 | a merge verify scope |
   | `df-reify.slice/df-verify-reify-…-60ae93770be3.scope` | 33 | a task verify scope |

   `df.slice` and `app.slice` are both 100 under `user@1000.service`. A reify merge weight now divides only
   `df-reify.slice`: the merge scope against reify's own daemon and agents and reify's own task and background
   scopes. It cannot take CPU from another project's slice, so the task's cross-project policy point is moot. The
   cost side becomes reify's own agents and task verifies, with other projects as a null check (§2).
3. **DF 7112 answered the "why did #5205 not help" question** [7112 §1, §2, §5]:
   - flat era (to 11-19): a local merge got 4.4-5.9 cores (era p50s), and contention cost it only about a fifth of
     them. Latency moved with the merge's own CPU work, not with the weight;
   - slice era before 9985: the merge scope used 0.89-1.00 of its weight-fair share. It was limited by its own
     demand, not by its weight;
   - after 9985, analytically: at equal weight beside the daemon, a merge wanting 8 or more cores is entitled to
     about 1.50 cores at the measured 07:20Z demand, against 3.09 before 9985;
   - it recommends folding its findings into 8827, and that DF 9984 set the daemon unit's weight below the merge
     scope's inside each project slice.
4. **DF 9984 overlaps this lever.** DF 9984 (pending; its dependencies 3394 and 9985 are done) owns item (2):
   "re-check whether 100/33/10 still expresses the intended merge:task:background ratio inside a slice where the
   daemon+agents sit at 100". Its data sources are DF 10456 (per-consumer CPU and stall samples, done) and DF 10463
   (`scripts/resource_report.py costs`, pending). A reify-yaml merge weight of 300 is the reify-only form of the
   same intra-slice change. §3 puts both routes to Leo.

## 1. The W36-W40 question

### (a) Per-phase data for W36-W40 does not exist

The ledger at `/home/leo/src/reify/data/verify-logs/verify-runs.jsonl`, read 2026-12-03T15:51Z, holds 4,804
lines: 4,803 records and 1 malformed line. The first record started 2026-10-14T13:32Z, the last
2026-12-03T15:44Z. Each host writes its own main checkout's ledger, so this one holds workstation runs only: the
LOCAL share this lever touches. No phase record of any W36-W40 verify exists.

### (b) Ledger-era decomposition, W42-W49

Commands (run from a checkout of this branch; every read is read-only). They read the snapshot of Appendix A.1,
the ledger as it stood at the read time, because the live ledger keeps growing and later W49 records would move
the W49 cells and the `post9985` window:

```bash
SNAP=/tmp/8827-ledger-snapshot     # Appendix A.1
python3 scripts/verify-ledger.py phase-report --ledger-dir "$SNAP"                                  # test legs, verify-runs strata
python3 scripts/verify-ledger.py phase-report --ledger-dir "$SNAP" --stratify agent-cargo           # test legs, agent-cargo strata
python3 scripts/verify-ledger.py phase-report --ledger-dir "$SNAP" --action lint                    # lint legs
python3 scripts/verify-ledger.py phase-report --ledger-dir "$SNAP" --action lint --stratify agent-cargo
python3 scripts/verify-ledger.py phase-report --ledger-dir "$SNAP" --min-samples 10 \
  --window flat=2026-11-05T00:23:00/2026-11-19T00:23:00 \
  --window slice=2026-11-19T00:23:00/2026-11-22T13:29:00 \
  --window post9985=2026-11-22T13:29:00/2026-12-03T16:00:00 --compare flat post9985   # and again with --stratify agent-cargo
```

`phase-report` always stratifies, so the pooled table below and the serial-phase attribution come from the
scripts in Appendix A.2 and A.3.

**Population.** A merge gate's lint and test legs are separate records. Passing merge test legs: n=314, all
carrying concurrency snapshots. Passing merge lint legs: n=457, one without snapshots. W42 starts on Wednesday
10-14 and W49 ends at the read time, so both are partial weeks.

**Strata.** By `other_verify_runs` (ruling D10, record level), the 314 test legs fall 0:1, 1:36, 2:151, 3:114,
4:10, 5:2. The zero bucket holds one leg in seven weeks (W46, 46.1 min). It is reported first and it is
inconclusive. Strata 2 and 3 carry the signal.

**Pooled weekly medians** (all strata together, test legs, minutes; Appendix A.2). These are not an effect
estimate, because the stratum mix moves between weeks. They are shown only to reconcile with the architect's leads,
which they reproduce exactly:

| week | n | wall | infra_pool | debug_nextest | release_nextest |
|---|---|---|---|---|---|
| W42 | 19 | 78.6 | 21.9 | 27.8 | 17.6 |
| W43 | 27 | 89.7 | 28.3 | 32.9 | 19.8 |
| W44 | 46 | 78.8 | 21.9 | 30.6 | 18.6 |
| W45 | 51 | 72.7 | 21.8 | 24.8 | 16.1 |
| W46 | 24 | 62.0 | 21.9 | 22.8 | 12.2 |
| W47 | 86 | 60.0 | 26.3 | 17.5 | 10.3 |
| W48 | 36 | 86.3 | 38.7 | 25.2 | 13.3 |
| W49 | 25 | 73.5 | 37.6 | 22.8 | 12.1 |

**Within stratum 2** (`other_verify_runs` = 2; per-record phase totals; medians in minutes; `phase-report`):

| week | n | wall p50 / p90 | infra_pool | debug_nextest | release_nextest | gui_feature_nextest | release_prebuild | debug pre-exec / exec |
|---|---|---|---|---|---|---|---|---|
| W42 | 6 | 64.1 / 108.8 | 18.6 | 25.9 | 15.9 | 5.7 | 5.6 | 11.1 / 14.8 |
| W43 | 13 | 89.4 / 119.4 | 29.0 | 33.1 | 18.2 | 4.4 | 3.8 | 10.3 / 24.1 |
| W44 | 14 | 70.7 / 101.1 | 20.4 | 26.3 | 15.9 | 3.6 | 3.2 | 9.0 / 15.6 |
| W45 | 26 | 69.2 / 88.4 | 19.7 | 24.3 | 15.8 | 3.5 | 2.1 | 6.4 / 17.3 |
| W46 | 14 | 58.2 / 72.6 | 21.7 | 21.2 | 10.7 | 3.0 | 2.2 | 6.7 / 12.4 |
| W47 | 42 | 57.0 / 87.7 | 23.8 | 17.3 | 10.9 | 2.5 | 1.9 | 6.4 / 11.0 |
| W48 | 25 | 85.3 / 95.7 | 37.2 | 25.4 | 13.0 | 3.9 | 2.7 | 9.1 / 14.5 |
| W49 | 11 | 71.2 / 86.8 | 37.6 | 18.9 | 12.6 | 3.5 | 2.8 | 8.0 / 11.6 |

**Within stratum 3:**

| week | n | wall p50 / p90 | infra_pool | debug_nextest | release_nextest | gui_feature_nextest | release_prebuild | debug pre-exec / exec |
|---|---|---|---|---|---|---|---|---|
| W42 | 8 | 96.7 / 113.3 | 22.9 | 28.7 | 22.8 | 7.6 | 10.5 | 11.2 / 18.6 |
| W43 | 11 | 92.3 / 125.9 | 28.9 | 32.3 | 20.8 | 8.5 | 5.1 | 11.8 / 19.6 |
| W44 | 27 | 88.2 / 122.8 | 22.7 | 31.2 | 22.2 | 7.9 | 8.4 | 12.3 / 18.0 |
| W45 | 20 | 79.1 / 98.2 | 23.2 | 25.1 | 16.4 | 3.9 | 2.5 | 7.4 / 15.4 |
| W46 | 7 | 71.0 / 112.7 | 22.8 | 28.4 | 14.3 | 6.7 | 7.9 | 14.4 / 14.0 |
| W47 | 28 | 59.2 / 82.4 | 22.5 | 17.6 | 9.9 | 3.1 | 2.8 | 7.0 / 10.6 |
| W48 | 9 | 101.4 / 113.1 | 41.6 | 26.9 | 15.7 | 6.9 | 3.2 | 10.8 / 15.1 |
| W49 | 4 | 102.0 / 111.1 | 46.7 | 41.2 | 13.3 | 4.6 | 3.0 | 21.6 / 19.1 |

Two movements, both inside a stratum, so neither is a concurrency-mix artefact:

- **W42-W47: the nextest phases fell.** In both strata `debug_nextest` fell from 25-33 to about 17.5 min and
  `release_nextest` from 16-23 to about 10 min. The debug split shows both build (pre-exec) and execution
  shrinking. `infra_pool` stayed at 19-24 min, apart from W43 (29).
- **W48-W49: `infra_pool` rose** from about 23 to 37-47 min, and `debug_nextest` partly returned (17.5 → 19-27; 41 in stratum 3's four W49 legs).
  The wall rose 57-59 → 71-102 min.

**Before and after the slice moves** (`--compare flat post9985`, `--min-samples 10`, seed 0, 2000 resamples;
B minus A medians in minutes, 95% interval):

| stratum | n flat / post | wall | infra_pool | debug_nextest | release_nextest | gui_feature_nextest |
|---|---|---|---|---|---|---|
| verify-runs 2 | 56 / 37 | +23.5 [+12.7, +31.5] | +17.8 [+12.8, +19.4] | +4.1 [+0.3, +8.0] | +1.0 [-1.1, +3.6] | +1.1 [+0.6, +2.0] |
| verify-runs 3 | 42 / 15 | +34.7 [+12.2, +47.1] | +19.1 [+11.0, +21.4] | +6.5 [+0.9, +14.7] | – | +1.4 [-0.6, +4.0] |
| agent-cargo 0 | 27 / 14 | +19.9 [+6.0, +29.0] | +17.4 [+9.5, +21.6] | +0.4 [-4.0, +3.9] | – | +0.4 [-0.6, +1.0] |
| agent-cargo 1 | 43 / 14 | +20.6 [-0.4, +37.6] | +15.2 [+8.0, +23.3] | +3.5 [-2.0, +9.5] | – | +2.1 [+0.3, +2.9] |
| agent-cargo 2 | 21 / 19 | +13.1 [+0.6, +27.8] | +15.5 [+8.0, +19.0] | +2.9 [-3.0, +7.0] | -1.0 [-5.2, +1.3] | +0.4 [-0.6, +1.6] |

`flat` is the 14 days before 3394 merged, `post9985` the 11 days since 9985 closed; the 3.5-day slice-only window
between them (30 test legs) is left out. A "–" is a phase below 10 samples in an arm. 9985 closed at
2026-11-22T13:29Z; the reinstall itself happened at or before that time, so a few post-reinstall legs may sit in
the `slice` window.

- **`infra_pool` explains most of the rise, and it rose with no agent cargo running.** In the agent-cargo zero
  stratum the wall rose 19.9 min, of which `infra_pool` was 17.4 and `debug_nextest` 0.4.
- **The CPU-bound nextest phases rose a little, and only where reify's own work competed**: `debug_nextest`
  +4.1 and +6.5 min in verify-runs strata 2 and 3, +2.9 to +3.5 (intervals spanning 0) with agent cargo present,
  +0.4 without.
- **Inside `infra_pool`, the serial sub-phase grew most.** From the records' `run_all` summaries (passing merge
  test legs, weekly medians; Appendix A.3): serial 10.1-11.2 min through W46, 13.0 in W47, 19.5 in W48, 17.9 in W49; the pool
  sub-phase 10.0-12.5 (19.0 in W43) → 15.1 / 15.4. Members per run 224 → 246 / 252, summed member-minutes 165 → 174 / 165.
  The member rows carry no phase (see below), so a member is attributed to the serial phase when its start falls
  inside that phase's window. Serial members per run went from 7 (W42-W47) to 12 (W48-W49). Mean serial minutes per
  run, W45-W47 against W48-W49: five members new to the serial phase (`test_canon_cache_host.sh` 0 → 2.05,
  `test_live_refs_namespace.sh` 0.10 → 0.73, `test_canon_run_host.sh` 0 → 0.32, `test_canon_interactive.sh`
  0 → 0.22, and one more under 0.1) add about 3.3 minutes; two existing ones slowed by about 4
  (`test_tree_sitter_pipeline.sh` 4.61 → 6.95, `test_verify_nextest_absent_suites.sh` 6.32 → 7.97). About 4
  minutes of the step's median wall in W48-W49 (4.1, 4.3) also falls outside the three `run_all` phases, against
  0.5-0.7 in W45-W47 and -1.5 to 1.2 in W42-W44 (a difference of medians, so approximate).

Hypothesis: the W48-W49 `infra_pool` rise is mostly a change in the infra suite itself (more members, a heavier
serial phase), not CPU starvation, because it appears in full with zero agent cargo. A merge-scope weight would
not recover it.

Hypothesis: the small `debug_nextest` rise where reify's own verifies and agents compete is the post-9985
entitlement loss 7112 projected (§0 item 3). It is the part a merge weight could recover: about 3-6 minutes of
the test leg.

The ledger's member rows have carried no `phase` field since W45 (W42-W44 rows have one): run_all.sh's
`member_finish` event record holds no phase, and `run_all_member()` does not derive one. The attribution above
therefore uses the phase windows in `run_all.summary.phases`.

**Lint legs** (n=457) are about 5% of a gate. Their medians are 1.5-5.8 min in strata 0-2 in every week.
Stratum 3 is bimodal: 13.9-19.2 min in W42-W44, W46 and W48, against 3.8-4.5 min in W45, W47 and W49, with
`clippy` the moving phase (7.8-9.5 against 1.9-3.1 min). The lint leg is a secondary outcome only (§2).

### (c) The composition hypothesis for W36-W40

The task's hypothesis: under `prefer_remote`, local merges are the overflow taken while the laptop is busy, so
they coincide with peak concurrency. runs.db holds no per-phase or per-process data for W36-W40, so this checks a
proxy. For every local `merge_verify` event (`runner = local`; start = event time minus `duration_ms`), it counts
the tasks inside their verify phase (`phase_enter` → `phase_exit`, phase `verify`) at the merge's start, the other
local merge verifies in flight, and whether a laptop merge verify was in flight. Weeks are ISO weeks of the start.
The probe (Appendix A.4) opened `file:…/runs.db?immutable=1` with `pragma temp_store=memory`, and wrote nothing.

| week | local merges | laptop merges | passed local wall mean / p50 min (n) | tasks in verify phase at start, p50 / mean | other local merges in flight, mean | laptop busy at start, share |
|---|---|---|---|---|---|---|
| W35 | 141 | 9 | 47.9 / 47.7 (121) | 24 / 23.3 | 0.07 | 0.03 |
| W36 | 82 | 2 | 50.6 / 48.9 (72) | 36 / 30.0 | 0.05 | 0.00 |
| W37 | 134 | 0 | 55.2 / 52.5 (122) | 31 / 29.2 | 0.06 | 0.00 |
| W38 | 122 | 6 | 59.8 / 58.4 (103) | 16 / 15.7 | 0.08 | 0.00 |
| W39 | 103 | 15 | 77.9 / 69.5 (83) | 15 / 14.2 | 0.11 | 0.02 |
| W40 | 59 | 59 | 93.0 / 86.1 (56) | 14 / 13.4 | 0.08 | 0.25 |
| W41 | 50 | 78 | 94.3 / 81.5 (49) | 14 / 12.9 | 0.08 | 0.32 |
| W42 | 15 | 67 | 66.9 / 72.3 (12) | 12 / 10.6 | 0.00 | 0.80 |

The weekly means here (50.6, 55.2, 59.8, 77.9, 93.0) are close to the task's 52 → 54 → 69 → 90 → 93 but not equal;
the task text does not give its exact filter.

A runs.db local merge is not one ledger record, which is why W42's 15 local merges (12 passed) sit beside 19
passing ledger merge test legs from a W42 that starts only on Wednesday 10-14: the ledger holds every merge-role
test leg run on this host, and only 4 of those 19 carry the head SHA of a local `merge_verify` event. 12 of the 19
ran in ephemeral `_merge-<id>` worktrees, 10 of them with a head no `merge_verify` event carries and 2 with a head
the laptop verified (Appendix A.5). Hypothesis: those are gates the merge lane re-ran inside one merge attempt, and
local re-checks of laptop-verified commits, which runs.db does not log as `merge_verify`.

Era boundaries: `max_concurrent_tasks` 48 → 24 on 2026-09-14 (start of W38); `prefer_remote` on 2026-09-30 (W40);
#5205's scope weights about 2026-10-04 (end of W40); agent governance on, then off, around 2026-10-13 (W42). W36-W39
precede `prefer_remote`, so the overflow hypothesis can bear on W40 only.

- **By this proxy, local merges did not start under more concurrency as they slowed.** Tasks in their verify phase
  at a local merge's start halved at the 48 → 24 cut (about 30 → 15) and kept falling through W40, while the passed
  local wall rose from about 50 to 93 min.
- **In W40 most local merges did not start while the laptop was busy** (share 0.25). So the W40 local merges were
  not mainly overflow, as far as runs.db shows.
- **Speculative merge verifies arrived in the same weeks**: the share of local merge verifies marked `speculative`
  was 0.00 through W37, 0.01 in W38, 0.12 in W39 and 0.41 in W40 (24 of 59).

Not reproduced in runs.db: the proxy counts tasks inside the verify phase, which includes tasks queued for the
host's test semaphore, not running `verify.sh` processes or CPU demand; host PSI and runqueue for W36-W40 were not
re-read (the task text reports them flat). So the composition hypothesis is not supported for W36-W40 in the
context used, and is not refuted for the host's real CPU contention.

Hypothesis: the W36-W40 local rise came from what each merge verify had to do (suite growth, speculative chains,
merge CPU work), not from the concurrency it met. This is the same direction as 7112's flat-era finding below; it
was not tested here.

### (d) Flat-era cores and CPU work per merge (from 7112)

7112 joined local merges to their scopes in the systemd journal, which starts 10-28, so it has no cores data for
W36-W40 either [7112 §3, §4]:

- a local merge's test leg ran at a p50 of 4.2-5.8 cores in every flat-era sub-era, p90 never above 7.2;
- a median merge cost 373 CPU-minutes up to 11-02 and 304 by 11-16 → 11-19, and the p50 latency fell 81.5 → 50.8 min
  in the same layout with the same weights;
- contention cost a merge about a fifth of its cores (5.59 cores below a runqueue ratio of 2, 4.34 at 4 and above);
- its best-supported alternative: the merge gate's wall is set mainly by its own serial, I/O and harness phases and
  its test parallelism, not by its CPU share.

The ledger era agrees in shape: the largest recent movement (`infra_pool`, §1(b)) did not depend on agent load.

## 2. Pre-registered A/B

This section is fixed before any toggle. It is committed on main, through the merge queue, before Leo's go is
asked for (§Decision), so the windows, outcomes and decision rule precede the data.

### Mechanism and projected entitlement

The lever sets `cpu.weight` on each new reify merge-role scope (DF `verify.py::_resolve_scope_cpu_weight`, read
at scope spawn). In the live layout (§0 item 2) it divides only `df-reify.slice`. Share of a fully contended
`df-reify.slice` that the merge scope is entitled to:

| siblings counted | weight 100 (arm A) | weight 300 (arm B) |
|---|---|---|
| service 100, governed slice 100, one task scope 33 (counting the governed slice) | 100/333 = 30.0% | 300/533 = 56.3% |
| service 100, one task scope 33 (the governed slice held 0 processes at the read, so it is not runnable) | 100/233 = 42.9% | 300/433 = 69.3% |
| service 100, two task scopes 33 | 100/266 = 37.6% | 300/466 = 64.4% |

In cores, at 7112's measured 07:20Z demand, a merge wanting 8 or more cores is entitled to about 1.50 cores at
equal weight beside the daemon, and about 2.10 when the daemon sits at a third of the merge's weight [7112 §2,
§5]. Weight 300 against the daemon's 100 is that same 3:1 ratio, so the projected gain at that demand is about
0.6 cores. The test leg uses 4-6 cores uncontended [7112 §4].

Caveats. A weight is proportional only among RUNNABLE siblings, and the kernel spreads a group's weight over the
CPUs in proportion to its load on each [7112 §2, citing the cross-project weights study's `mechanisms.md` M2].
Under oversubscription the split decays toward parity; this task's planning cited reify task 9698's measurement
for that, which this study did not re-read. And a weight lifts only a phase that is CPU-starved: 7112 found the merge scope
demand-limited before 9985, and §1(b) found the largest recent rise (`infra_pool`) present with no agent cargo.

Projected effect, from §1(b): the CPU-bound `debug_nextest` lost 3-6 minutes after 9985 where reify's own work
competed. A full recovery of that is the most the lever is expected to buy on the test leg; the weights study's
model gave 2-5 minutes [7112 §5].

### Arms and their length

- **Arms:** A = 100 (today), B = 300. Order **A1-B-A2**, to bound drift: A1 and A2 bracket B.
- **Length: two weeks per arm, six weeks in all.** Sized from the ledger:
  - per-week passing local merge test legs, W42-W49: stratum 2 held 6-42 (median 14), stratum 3 held 4-28
    (median 10). Two-week arms reach 10 per arm in both strata in every past two-week pair; one-week arms miss
    stratum 3 in four of eight weeks and stratum 2 in one;
  - bootstrap 95% intervals (`--min-samples 10`, seed 0) on adjacent past windows at weight 100. One-week arms
    (W44→W45, W45→W46, W46→W47, W47→W48): stratum-2 wall width 18.9-22.3 min. Two-week arms, on the two pairs tried:
    10-19→11-02 against 11-02→11-16 (both flat era) gave wall width 20.4 (stratum 2) and 27.2 (stratum 3), and
    `debug_nextest` width 8.3 and 9.3; 10-26→11-09 against 11-09→11-23 (the second window spans the 3394 move)
    gave wall 14.3 and 18.1, and `debug_nextest` 4.8 and 6.8;
  - **drift at constant weight is as large as the effect sought.** The flat-era pair (10-19→11-02 against
    11-02→11-16), with no weight or layout change, differs by -13.4 [-25.5, -5.1] min in stratum-2 wall and -6.7 [-11.0, -2.7] in
    `debug_nextest`. W47→W48 (across the 9985 reinstall) differs by +28.3 [+17.0, +39.2];
  - **minimum detectable effect** (half an interval width): about 7-14 minutes on the test-leg wall and about
    2.5-4.5 minutes on `debug_nextest`, against a projected 3-6 minutes. Longer arms help little: doubling the arm
    narrowed the interval on one pair and not on the other, because drift inside a window widens it. So the design
    can confirm only an effect larger than projected, and a null result will not show the lever useless.
- **Windows are relative to T0**, the time Leo's `reload_config` returns with the key applied (§Toggle):
  - A1 = [T0 − 14 d, T0) at weight 100, already in the ledger when the toggle happens. T0 is chosen without
    running `phase-report` over the A1 window, so A1 cannot be picked for a favourable baseline;
  - B = [T0, T0 + 14 d) at 300;
  - A2 = [T0 + 14 d + R, T0 + 28 d + R) at 100, where R is the time the rollback reload returns minus
    (T0 + 14 d). A record belongs to the window holding its `started_at`.

### Population and outcomes

- **Population:** the workstation ledger, `role` merge, `action` test, `verdict` pass. The lint leg (`--action
  lint`) is secondary. It holds every merge-role test leg run on this host, not only the merge queue's logged
  verifies: legs in `_merge-verify`, `_spec-<n>`, ephemeral `_merge-<id>`, `_driftcheck-<id>` and `_mainprobe-<id>`
  worktrees (§1(c), Appendix A.5). This study did not trace whether each class's scope is spawned with the merge
  weight. Their mix is a logged confound (below).
- **Primary outcome:** the test-leg wall `median_diff` per `other_verify_runs` stratum (D10), for B − A1 and for
  B − A2. The zero bucket is listed first and is expected to be inconclusive: it held one leg in seven weeks.
  **Decisive strata: 2 and 3**, the only ones expected to reach `--min-samples 10` per arm.
- **Secondary outcomes:**
  - the CPU-bound phases: `debug_nextest` (and its pre-exec / exec split), `release_nextest`,
    `gui_feature_nextest`; `clippy` in the lint leg;
  - the same comparisons under `--stratify agent-cargo` (agent cargo is the lever's actual competitor after 9985);
  - the drift gauge A2 − A1, for wall and `debug_nextest`.

### Decision rule (fixed now)

Adopt 300 only if all of these hold:

1. in each decisive stratum, BOTH B − A1 and B − A2 have a wall `median_diff` at or below **−5 minutes**, with the
   95% interval excluding 0;
2. the drift gauge A2 − A1 has a wall interval that includes 0 in each decisive stratum; otherwise the run is
   **inconclusive**, whatever B shows;
3. the cost guardrails below held for the whole B arm.

Anything else is no-adopt, and the weight stays at 100. A secondary outcome never adopts on its own, but a
`debug_nextest` B − A1 and B − A2 both at or below −3 minutes with intervals excluding 0 is reported as "the lever
reaches the CPU-bound phase", to inform DF 9984.

### Cost side, read in the same windows

- **Reify local task-verify legs:** `phase-report --role task --action test` and `--action lint`, same windows,
  same `--compare`. Since 2026-11-16 (`verify_task_host_policy: remote_all`) these are the task legs that ran on
  the workstation; ledger counts W42-W49 were 48-219 test legs per week. Their wall is composition-sensitive: a
  task verify is scoped to the modules the task touched, so its wall moves with what tasks touched in the window.
  A `--scope` filter would not help: 1,134 of the 1,135 passing task test legs in W42-W49 carry `scope` branch
  and `profile` debug, and their walls run from 1.2 to 102.9 min (Appendix A.6).
- **Reify agent CPU stall:** dark-factory `data/load-samples.db` (DF 10456): metric `own_cpu_some10` (cpu.pressure
  some avg10) for the leaf `orchestrator-reify.service`, and `consumer_cpu_usec` per consumer. Once DF 10463 lands,
  `scripts/resource_report.py costs` per verify role and leg. This study could not read the database: an
  `immutable=1` open reported `database disk image is malformed` against the live WAL, and `mode=ro` needs to write
  a `-shm` file outside this worktree. The readout must run where it can read it.
- **Reify landings per day:** runs.db `merge_finalized` events with `state` `done`, per UTC day. W44: 109 in 7
  days, 15.6 per day.
- **Other projects' local merge walls, as a null check:** each project's `data/orchestrator/runs.db`
  `merge_verify` events with `runner` local. Expected unchanged, because the weight is intra-slice.

### Rollback triggers (during B)

Roll back to 100 at once (same procedure as §Toggle) if either holds, read daily from day 3 of B:

- reify local task test-leg p50 in stratum 1 or 2 (once that stratum has at least 10 B-arm legs) more than **25%**
  above the same stratum's A1 p50. This trigger is composition-sensitive (Cost side above): it can fire on a
  change in what tasks touched, and a real cost can hide behind one. Before rolling back on it, read the
  per-phase medians the same `phase-report` lists for that stratum in A1 and B: roll back only if a phase with at
  least `--min-samples` legs in both arms (`debug_nextest` first) also rose by more than 25%. A wall rise that no
  such phase shows is a mix change: it is logged, not acted on. The reverse, such a phase up by more than 25%
  while the wall is not, is reported as a cost in the readout;
- reify landings per day, as a 3-day mean, below **15.6** (the W44 rate, the existing `max_concurrent_tasks`
  tripwire in `dark-factory-orchestrator.yaml`).

A rollback ends B early. The readout then reports B as truncated, and the decision rule's condition 3 fails.

### Confounds

- Freeze every other verify-pipeline config edit (any key `bash scripts/verify-pipeline-guard.sh
  requires-full-gate` flags, and every `verify_*` yaml key) from T0 − 14 d to the end of A2. Log every orchestrator
  deploy or restart, and every change to `scripts/verify.sh` or `tests/infra/run_all.sh`'s membership, with its
  time, in the readout. The infra suite moved by 15-19 minutes inside two weeks with no config change (§1(b)), so
  this log is what makes a step change attributable.
- The laptop is unaffected: its `*-laptop.yaml` files set no weights (DF cross-project-weights-study critic A1;
  not re-read here). Merges the laptop runs are outside the workstation ledger anyway.
- DF's S16 config-shape PRD may move `verify_cgroup_cpu_weight_*` into a submodel. Re-check the key spelling
  against DF `orchestrator/src/orchestrator/config.py` and its `RELOADABLE_FIELDS` before toggling (today:
  `verify_cgroup_cpu_weight_merge`, `Field(default=100, ge=1, le=10000)`, reloadable).
- A DF 9984 change to intra-slice weights during the run invalidates it.
- **Lane and speculative mix.** The population's legs come from several worktree classes (Population, above),
  and the classes differ in wall. W45-W49 test-leg medians (Appendix A.5): `_merge-verify` 63.4 min (n=76),
  `_spec-<n>` 66.5 (100), `_driftcheck-<id>` 76.7 (6), ephemeral `_merge-<id>` 89.2 (39). That spread is several
  times the projected effect of 3-6 minutes. The speculative share also moves: runs.db's local `merge_verify` events were speculative
  in 9 of 19 in W46, 65 of 115 in W47, 33 of 43 in W48 and 23 of 28 in W49. The readout logs per arm the
  population's legs by lane class and by whether a local `merge_verify`, a laptop one or none carries their head,
  and the speculative share of local `merge_verify` events (Appendix A.5 with the arm's bounds). The decision rule
  is unchanged, but a lane class or speculative share differing by more than 10 percentage points between B and
  an A arm is reported beside that comparison as a confound.

### Readout

At T0 + 28 d + R, from a checkout that has this tool:

```bash
LD=/home/leo/src/reify/data/verify-logs
W="--window A1=<T0-14d>/<T0> --window B=<T0>/<T0+14d> --window A2=<T0+14d+R>/<T0+28d+R> --min-samples 10 --seed 0"
python3 scripts/verify-ledger.py phase-report --ledger-dir "$LD" $W --compare A1 B
python3 scripts/verify-ledger.py phase-report --ledger-dir "$LD" $W --compare A2 B   # gives B - A2
python3 scripts/verify-ledger.py phase-report --ledger-dir "$LD" $W --compare A1 A2  # the drift gauge, A2 - A1
# repeat each with --stratify agent-cargo, with --action lint, and with --role task --action test / lint
# the lane and speculative mix per arm (§2 Confounds), from the Appendix A.5 directory:
python3 a5_population.py "$LD/verify-runs.jsonl" /home/leo/src/reify/data/orchestrator/runs.db <arm START> <arm END>
```

Ready-to-file readout task (file it when the toggle happens, with a delayed milestone of T0 + 28 d + R, the total
arm length plus the rollback latency):

> **8827 readout: local merge weight A/B (A1 100 / B 300 / A2 100).** Run the three `phase-report --compare`
> commands of `plans/local-merge-weight-experiment-2026-12.md` §2 Readout with the recorded T0 and R, under both
> strata, for merge test and lint legs and for task test and lint legs. Read the cost side (load-samples.db
> `own_cpu_some10` for `orchestrator-reify.service`, landings per day, other projects' local merge walls). Apply
> the §2 decision rule as written, report the zero bucket first, list the deploy/restart/suite-change log and
> each arm's lane and speculative mix (§2 Confounds), and
> recommend keep-300 or revert-to-100. Do not change the rule after seeing the data. Files:
> `plans/local-merge-weight-experiment-2026-12.md` (append §4 Readout).

## 3. Recommendation

**Do not run 8827's override as a standalone A/B now. Fold the question into DF 9984.**

Why, from §1 and 7112:

- the effect the lever can buy is small: at most the 3-6 minutes of CPU-bound `debug_nextest` lost after 9985,
  about 0.6 cores at 7112's demand point, on the local share only (local merge verifies were 33-37% of reify's merge
  verifies in W48-W49, from runs.db);
- the measurement cannot resolve it: the minimum detectable effect on the test-leg wall is 7-14 minutes, and
  adjacent two-week windows at constant weight already differ by 13 minutes (§2);
- the largest recent loss (`infra_pool`, +15-19 minutes since the flat era) appears with no agent cargo, so no
  weight recovers it (§1(b));
- 7112's own recommendation is the same change made for every project at once: the daemon unit below the merge
  scope inside each project slice, owned by DF 9984, with DF 10456/10463 as its data.

The two routes, with what each costs:

| route | what it does | cost |
|---|---|---|
| **(1) run 8827: reify yaml `verify_cgroup_cpu_weight_merge: 300`** | the reify-side test of 7112's "daemon below merge" finding | six weeks of a frozen verify-pipeline config; up to 46% less CPU for reify's agents and task verifies whenever a merge contends for `df-reify.slice` (service share 100/233 → 100/433 of the slice); a readout task; and a result that can confirm only an effect larger than the projected one (detectable 7-14 min against a projected 3-6) |
| **(2) fold into DF 9984 (recommended)** | one re-derivation of the intra-slice split for every project, from 10456 per-consumer stall data | no reify-side config freeze; 9984 is pending and low priority, so nothing lands soon; 9984 should use `phase-report --window/--compare` as its reify readout |

**The full remedy for the local merge wall is not a weight.** Within the ledger era the wall moved with the merge
gate's own content: `debug_nextest` fell 8-15 minutes and `release_nextest` 6-13 over W42-W47, and `infra_pool` rose 15-19 minutes in
W48-W49 with no agent load (§1(b)), which matches 7112's flat-era reading. Its real cost is infra-suite work on the
serial phase: since W48 it holds five more members (the canonical-build-path `test_canon_*` tests among them, about
3.3 minutes) and two slower ones (about 4 minutes), with about 4 more minutes outside the `run_all` phases (§1(b)).
That is outside this task's scope.

## Toggle (for Leo only)

Only after a go (§Decision), and only after this file is on main:

1. Re-check the key spelling (§2 Confounds).
2. Add one line to `dark-factory-orchestrator.yaml`, directly below `verify_use_cgroup_scope: true`:

   ```yaml
   # 8827 A/B arm B (Leo go <date>): merge scopes 300 inside df-reify.slice; plans/local-merge-weight-experiment-2026-12.md
   verify_cgroup_cpu_weight_merge: 300
   ```

3. Commit it first: through the merge queue on a task branch, or, when `mcp__escalation__get_merge_queue` shows
   `depth: 0`, as a hook-gated docs commit on main (CLAUDE.md, Landing on main). Never `--no-verify`.
4. Call `mcp__escalation__reload_config` (no arguments). Read the returned `applied` and `restart_required`
   dispositions, not the top-level `reloaded` flag: the key must be `applied`. Record that return time as T0.
5. Confirm on the next merge leg that the merge scope reads 300 and task scopes stay 33:

   ```bash
   for f in /sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/df.slice/df-reify.slice/df-verify-reify-*.scope/cpu.weight; do echo "$f $(cat "$f")"; done
   ```
6. File the readout task (§2 Readout) with its delayed milestone.
7. Rollback, at T0 + 14 d or on a §2 trigger: the same edit back to 100 (or delete the line), the same commit path,
   the same `reload_config` check; record its return time to derive R.

## Decision

Leo is asked for one of:

- **go**, with a T0 (A1 is the 14 days before it, which the ledger already holds), accepting the cost in route (1);
- **no-go**, leaving the weight at 100;
- **fold into DF 9984** (recommended, §3): close the 8827 experiment arm unrun, and have 9984 cite this study and
  use `phase-report --window/--compare` as its reify readout.

The go-request reaches Leo as a decision gate spawned from task 8827, so it fires only after this study is on main.

## Appendix: the read-only probes behind §1 and §2

Added on review of steps 8 and 9, so that every table above can be re-derived. Every probe only reads: the ledger
through a copy, runs.db through an `immutable=1` open with `pragma temp_store=memory`.

### A.1 The ledger snapshot

```bash
SNAP=/tmp/8827-ledger-snapshot; mkdir -p "$SNAP"
head -n 4804 /home/leo/src/reify/data/verify-logs/verify-runs.jsonl > "$SNAP/verify-runs.jsonl"
```

The ledger is append-only, so its first 4,804 lines are the ledger as read at 2026-12-03T15:51Z: 4,803 records and
1 malformed line, the last record started 15:44:36Z. Every ledger number in §1 and §2 reproduces from it, the
`phase-report` tables included.

### A.2-A.6 Scripts

Save each block below under its file name in one scratch directory and run it from there. `ledger_lib.py` is
shared by the ledger scripts; they read passing merge test legs unless a script asks for another role.

`ledger_lib.py`:

```python
import json, re, statistics
from datetime import datetime, timezone

def legs(path, role="merge", action="test", verdict="pass"):
    for line in open(path, encoding="utf-8", errors="replace"):
        try:
            r = json.loads(line)
        except ValueError:
            continue
        if isinstance(r, dict) and (r.get("role"), r.get("action"), r.get("verdict")) == (role, action, verdict):
            yield r

def week(epoch):
    return f"W{datetime.fromtimestamp(epoch, timezone.utc).isocalendar()[1]:02d}"

def minutes(values):
    return f"{statistics.median(values) / 60:.1f}" if values else "-"

def lane_class(lane):
    return re.sub(r"-[0-9a-f]{8}$|-\d+$", "-*", (lane or "").rsplit("/", 1)[-1])
```

**A.2 Pooled weekly medians** (§1(b)). `python3 a2_pooled.py "$SNAP/verify-runs.jsonl"` prints week, n, and the
median wall, `infra_pool`, `debug_nextest` and `release_nextest` in minutes. Phase totals are per record, as in
`phase-report`.

`a2_pooled.py`:

```python
import sys
from ledger_lib import legs, week, minutes
cells = {}
for r in legs(sys.argv[1]):
    cell = cells.setdefault(week(r["started_at"]), {"wall": []})
    cell["wall"].append(r["wall_secs"])
    totals = {}
    for s in r["steps"]:
        if isinstance(s.get("wall_secs"), (int, float)):
            totals[s["phase"]] = totals.get(s["phase"], 0) + s["wall_secs"]
    for phase, total in totals.items():
        cell.setdefault(phase, []).append(total)
for w, cell in sorted(cells.items()):
    print(w, len(cell["wall"]), *(minutes(cell.get(p, [])) for p in ("wall", "infra_pool", "debug_nextest", "release_nextest")))
```

**A.3 Serial-phase attribution** (§1(b)). `python3 a3_serial.py "$SNAP/verify-runs.jsonl"` prints per week the
median serial and pool sub-phase walls, members per run, summed member-minutes, serial members per run and the
minutes outside the three phases; then each serial-phase member's mean minutes per run, W45-W47 against W48-W49.
A member is in the serial phase when its `started_at` falls in that phase's window.

`a3_serial.py`:

```python
import statistics, sys
from ledger_lib import legs, week
med = lambda values: statistics.median(values) / 60
span = lambda w: w["ended_at"] - w["began_at"]
runs = [(week(r["started_at"]), s["wall_secs"], s["run_all"]) for r in legs(sys.argv[1]) for s in r["steps"]
        if s.get("phase") == "infra_pool" and (s.get("run_all") or {}).get("summary")]

def serial_rows(block):
    w = block["summary"]["phases"]["serial"]
    return [m for m in block["members"] if m["started_at"] is not None and w["began_at"] <= m["started_at"] < w["ended_at"]]

for w in sorted({w for w, _, _ in runs}):
    rows = [(wall, b) for x, wall, b in runs if x == w]
    phase = {n: med([span(b["summary"]["phases"][n]) for _, b in rows if n in b["summary"]["phases"]]) for n in ("pool", "serial", "retry")}
    print(w, len(rows), "serial %.1f pool %.1f" % (phase["serial"], phase["pool"]),
          "members", statistics.median(len(b["members"]) for _, b in rows),
          "member-min %.0f" % med([sum(m["ended_at"] - m["started_at"] for m in b["members"] if m["started_at"] is not None) for _, b in rows]),
          "serial-members", statistics.median(len(serial_rows(b)) for _, b in rows),
          "outside %.1f" % (med([wall for wall, _ in rows]) - sum(phase.values())))

def mean_serial_minutes(weeks):
    chosen = [b for w, _, b in runs if w in weeks]
    totals = {}
    for b in chosen:
        for m in serial_rows(b):
            totals[m["name"]] = totals.get(m["name"], 0) + (m["ended_at"] - m["started_at"]) / 60 / len(chosen)
    return totals

before, after = mean_serial_minutes({"W45", "W46", "W47"}), mean_serial_minutes({"W48", "W49"})
for name in sorted(before.keys() | after.keys(), key=lambda n: before.get(n, 0) - after.get(n, 0)):
    print(f"{name:45s} {before.get(name, 0):5.2f} -> {after.get(name, 0):5.2f}")
```

**A.4 runs.db composition probe** (§1(c)). `python3 a4_runsdb.py /home/leo/src/reify/data/orchestrator/runs.db`
prints one line per week, W35-W42, in the table's column order, plus the speculative count behind the shares
quoted under the table.

`a4_runsdb.py`:

```python
import json, sqlite3, statistics, sys
from datetime import datetime, timezone
db = sqlite3.connect(f"file:{sys.argv[1]}?immutable=1", uri=True)
db.execute("pragma temp_store=memory")
LO, HI = "2026-08-17", "2026-10-26"
epoch = lambda ts: datetime.fromisoformat(ts).timestamp()
merges = []
for ts, data in db.execute("select timestamp, data from events where event_type = 'merge_verify' "
                           "and timestamp >= ? and timestamp < ?", (LO, HI)):
    d = json.loads(data)
    merges.append({"start": epoch(ts) - d["duration_ms"] / 1000, "end": epoch(ts), **d})
verify, open_at = [], {}
for ts, task, kind in db.execute("select timestamp, task_id, event_type from events where phase = 'verify' and event_type "
                                 "in ('phase_enter', 'phase_exit') and timestamp >= ? and timestamp < ? order by timestamp", (LO, HI)):
    if kind == "phase_enter":
        open_at[task] = epoch(ts)
    elif task in open_at:
        verify.append((open_at.pop(task), epoch(ts)))
covering = lambda spans, t: sum(1 for a, b in spans if a <= t < b)
spans = lambda runner, skip=None: [(m["start"], m["end"]) for m in merges if m["runner"] == runner and m is not skip]
for w in range(35, 43):
    rows = [m for m in merges if datetime.fromtimestamp(m["start"], timezone.utc).isocalendar()[1] == w]
    local = [m for m in rows if m["runner"] == "local"]
    walls = [(m["end"] - m["start"]) / 60 for m in local if m["passed"]]
    tasks = [covering(verify, m["start"]) for m in local]
    print(f"W{w} local {len(local)} laptop {len(rows) - len(local)} wall {statistics.mean(walls):.1f} / {statistics.median(walls):.1f} ({len(walls)})",
          f"tasks {statistics.median(tasks)} / {statistics.mean(tasks):.1f}",
          f"others {statistics.mean(covering(spans('local', m), m['start']) for m in local):.2f}",
          f"laptop-busy {statistics.mean(covering(spans('laptop'), m['start']) > 0 for m in local):.2f}",
          f"speculative {sum(1 for m in local if m.get('speculative'))}/{len(local)}")
```

**A.5 Population reconciliation and lane mix** (§1(c), §2 Population and Confounds). `python3 a5_population.py
"$SNAP/verify-runs.jsonl" /home/leo/src/reify/data/orchestrator/runs.db` counts, per week, the passing merge test
legs by worktree class and by which runner's `merge_verify` event carries their head SHA (`none`: no event does),
the median wall per class, and the speculative share of local `merge_verify` events by start week. Given
`START END` (ISO, naive is UTC) it reports that one half-open window instead: the readout's per-arm mix. The
Confounds medians are `... 2026-11-02T00:00:00 2026-12-03T16:00:00` (W45 to the read time).

`a5_population.py`:

```python
import collections, json, sqlite3, statistics, sys
from datetime import datetime, timezone
from ledger_lib import legs, week, lane_class
ledger, runs_db, *bounds = sys.argv[1:]


def instant(text):  # naive ISO times are UTC
    moment = datetime.fromisoformat(text)
    return (moment if moment.tzinfo else moment.replace(tzinfo=timezone.utc)).timestamp()


span = [instant(b) for b in bounds]
group = (lambda t: "window" if span[0] <= t < span[1] else None) if span else week
db = sqlite3.connect(f"file:{runs_db}?immutable=1", uri=True)
db.execute("pragma temp_store=memory")
runners, speculative = {}, collections.Counter()
for ts, data in db.execute("select timestamp, data from events where event_type = 'merge_verify' and timestamp >= '2026-10-01'"):
    d = json.loads(data)
    runners.setdefault(d["merge_sha"], set()).add(d["runner"])
    g = group(datetime.fromisoformat(ts).timestamp() - d["duration_ms"] / 1000)
    if g and d["runner"] == "local":
        speculative[g, bool(d.get("speculative"))] += 1
table, walls = collections.Counter(), {}
for r in legs(ledger):
    g = group(r["started_at"])
    if g:
        table[g, lane_class(r.get("lane")), "/".join(sorted(runners.get(r.get("head"), ()))) or "none"] += 1
        walls.setdefault((g, lane_class(r.get("lane"))), []).append(r["wall_secs"] / 60)
for key in sorted(table):
    print(*key, table[key])
for key in sorted(walls):
    print(*key, f"median wall {statistics.median(walls[key]):.1f} min (n={len(walls[key])})")
for g in sorted({key[0] for key in table}):
    print(g, "local merge_verify speculative", speculative[g, True], "of", speculative[g, True] + speculative[g, False])
```

**A.6 Task-leg scope mix** (§2 Cost side). `python3 a6_task_scope.py "$SNAP/verify-runs.jsonl"` counts the passing
task test legs by `scope` and `profile`, and gives the wall range of the `branch` / `debug` ones.

`a6_task_scope.py`:

```python
import collections, sys
from ledger_lib import legs
task = list(legs(sys.argv[1], role="task"))
print(collections.Counter((r.get("scope"), r.get("profile")) for r in task))
walls = [r["wall_secs"] / 60 for r in task if (r.get("scope"), r.get("profile")) == ("branch", "debug")]
print(f"branch/debug walls {min(walls):.1f} to {max(walls):.1f} min")
```

An `immutable=1` open ignores runs.db's live WAL, so the newest events (here W48-W49) can grow by a few once the WAL
is checkpointed. W35-W47 are settled.
