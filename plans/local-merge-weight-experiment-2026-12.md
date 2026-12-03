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

Commands (run from a checkout of this branch; every read is read-only):

```bash
LD=/home/leo/src/reify/data/verify-logs
python3 scripts/verify-ledger.py phase-report --ledger-dir "$LD"                                  # test legs, verify-runs strata
python3 scripts/verify-ledger.py phase-report --ledger-dir "$LD" --stratify agent-cargo           # test legs, agent-cargo strata
python3 scripts/verify-ledger.py phase-report --ledger-dir "$LD" --action lint                    # lint legs
python3 scripts/verify-ledger.py phase-report --ledger-dir "$LD" --action lint --stratify agent-cargo
python3 scripts/verify-ledger.py phase-report --ledger-dir "$LD" --min-samples 10 \
  --window flat=2026-11-05T00:23:00/2026-11-19T00:23:00 \
  --window slice=2026-11-19T00:23:00/2026-11-22T13:29:00 \
  --window post9985=2026-11-22T13:29:00/2026-12-03T16:00:00 --compare flat post9985   # and again with --stratify agent-cargo
```

**Population.** A merge gate's lint and test legs are separate records. Passing merge test legs: n=314, all
carrying concurrency snapshots. Passing merge lint legs: n=457, one without snapshots. W42 starts on Wednesday
10-14 and W49 ends at the read time, so both are partial weeks.

**Strata.** By `other_verify_runs` (ruling D10, record level), the 314 test legs fall 0:1, 1:36, 2:151, 3:114,
4:10, 5:2. The zero bucket holds one leg in seven weeks (W46, 46.1 min). It is reported first and it is
inconclusive. Strata 2 and 3 carry the signal.

**Pooled weekly medians** (all strata together, test legs, minutes). These are not an effect estimate, because
the stratum mix moves between weeks. They are shown only to reconcile with the architect's leads, which they
reproduce exactly:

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
  test legs, weekly medians): serial 10.1-11.2 min through W46, 13.0 in W47, 19.5 in W48, 17.9 in W49; the pool
  sub-phase 10.0-12.5 (19.0 in W43) → 15.1 / 15.4. Members per run 224 → 246 / 252, summed member-minutes 165 → 174 / 165.

Hypothesis: the W48-W49 `infra_pool` rise is mostly a change in the infra suite itself (more members, a heavier
serial phase), not CPU starvation, because it appears in full with zero agent cargo. A merge-scope weight would
not recover it.

Hypothesis: the small `debug_nextest` rise where reify's own verifies and agents compete is the post-9985
entitlement loss 7112 projected (§0 item 3). It is the part a merge weight could recover: about 3-6 minutes of
the test leg.

The ledger cannot separate serial from pool members after W44: the `members[].phase` field is null in every record from W45 on
(and in part of W44). The serial/pool split above therefore comes from `run_all.summary.phases`, not from the
member list.

**Lint legs** (n=457) are about 5% of a gate. Their medians are 1.5-5.8 min in strata 0-2 in every week.
Stratum 3 is bimodal: 13.9-19.2 min in W42-W44, W46 and W48, against 3.8-4.5 min in W45, W47 and W49, with
`clippy` the moving phase (7.8-9.5 against 1.9-3.1 min). The lint leg is a secondary outcome only (§2).

### (c) The composition hypothesis for W36-W40

The task's hypothesis: under `prefer_remote`, local merges are the overflow taken while the laptop is busy, so
they coincide with peak concurrency. runs.db holds no per-phase or per-process data for W36-W40, so this checks a
proxy. For every local `merge_verify` event (`runner = local`; start = event time minus `duration_ms`), it counts
the tasks inside their verify phase (`phase_enter` → `phase_exit`, phase `verify`) at the merge's start, the other
local merge verifies in flight, and whether a laptop merge verify was in flight. Weeks are ISO weeks of the start.
The probe opened `file:…/runs.db?immutable=1` with `pragma temp_store=memory`, and wrote nothing.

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

Era boundaries: `max_concurrent_tasks` 48 → 24 on 2026-09-14 (start of W38); `prefer_remote` on 2026-09-30 (W40);
#5205's scope weights about 2026-10-04 (end of W40); agent governance on, then off, around 2026-10-13 (W42). W36-W39
precede `prefer_remote`, so the overflow hypothesis can bear on W40 only.

- **By this proxy, local merges did not start under more concurrency as they slowed.** Tasks in their verify phase
  at a local merge's start halved at the 48 → 24 cut (about 30 → 15) and kept falling through W40, while the passed
  local wall rose from about 50 to 93 min.
- **In W40 most local merges did not start while the laptop was busy** (share 0.25). So the W40 local merges were
  not mainly overflow, as far as runs.db shows.
- **Speculative merge verifies arrived in the same weeks**: the share of local merge verifies marked `speculative`
  was 0.00 through W37, 0.01 in W38, 0.12 in W39 and 0.40 in W40.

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
