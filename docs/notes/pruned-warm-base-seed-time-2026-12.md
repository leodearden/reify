# Does the pruned warm-base generation cut seed time at equal verify load?

**Task #9616 | 2026-12-02** | read-only measurement; nothing on the host, in `scripts/` or in config changed.

Companion data: `docs/notes/pruned-warm-base-seed-time-2026-12.seeds.tsv` (one row per seed; section 9
says which sections it reproduces), `...loop0.tsv` (the 858 loop0 `sar -d` samples of section 7) and
`...canary.txt` (the 36 merge-lane lines of section 8). The record prune is task #9614 (`refresh-warm-base.sh` Step 3b passes
`--prune-dead-unit-records`); its first generation is gen.606 (built 2026-11-01 07:03Z, 81,459 entries, task
#9623's done record). gen.602 held 164,254 entries, 80,118 of them in dead compile units (task #9614).

## 1. Answer

The clone fell by more than the ~50% the entry count alone predicts, but the excess is small and is not
resolved in every cell. Clone p50 went from 86.5 s (gen.605, 127 seeds, Nov 1 00:06-06:56Z) to 27.8 s
(gen.606, 1,265 seeds): ratio 0.321, bootstrap 95% CI [0.251, 0.434], Mann-Whitney p ~ 5e-39, against 0.496
(81,459 / 164,254) if only file count mattered. The same-hours control (gen.606 on Nov 2 00:02-07:03Z, 313
seeds) gives 0.299 [0.231, 0.404]. The two sides did not run at equal load: gen.605 saw 2.3 live verifies on
average against 1.7, and a merge verify was live at 66% of its clone midpoints against 23%, so the raw ratio
overstates the prune. Adjusting log clone time for the ledger's all-role and merge-role concurrency gives 0.372
[0.319, 0.434] (control 0.362 [0.302, 0.437]), which is ms per entry down about 25% (0.75 [0.64, 0.87]). The
post-clone phases, which do not scale with base entries, fell 16% under the same adjustment (0.84 [0.74, 0.94]),
so part of the fall is residual load relief; dividing it out leaves 0.445 [0.384, 0.519], whose upper end
reaches 0.496 (bootstrap P(ratio >= 0.496) = 0.08). Where load is best matched (three or more live verifies,
post-clone flat at 0.97) the ratio is 0.351 [0.278, 0.450], which excludes 0.496 (ms per entry down about 30%);
the cell with two live verifies and no merge verify (0.469 [0.243, 0.634], n 25 vs 299) is consistent with file
count only. So "file count only" is not excluded overall, and "somewhat worse than proportional" fits better.
Candidates: loop-device saturation is **consistent with the data, but not separated from metadata-cache
residency** (an 81k-entry tree is likelier to stay in the dentry, inode and page cache while verify builds churn
memory, which predicts the same load-dependent, more-than-proportional fall; gen.606 was also cloned hot, and the
same-hours control, 17-24 h later, rules out freshness only); the deep-merge canary is **refuted** as the cause
of this fall (identical config in both windows; no chain was built in the gen.605 window or in the control
hours); base staleness is **refuted** for this fall (`ndelta` and `ncand` do not differ between the sides, and
the ratio is unchanged after adjusting for `ndelta`). The Nov 4 and Nov 7 "anomalies" (clone p50 ~13 s) are
idle-host windows (Nov 4 04:12-08:00Z, Nov 7 13:49-17:12Z, zero live verifies in the ledger), not a generation
effect: at zero live verifies the pruned clone is 9.3 s p50 (1,403 seeds), against 27-35 s at one to four.

## 2. Data and its limits

| Source | Span | Used for | Limit |
|---|---|---|---|
| syslog extracts of `warm-lane-gc-sweep.sh` lines (`/tmp/9616-evidence/syslog/syslog.{4,3,2}.warm-lane-gc.log`) | 2026-11-01 00:02Z -> 11-22 | per-seed phase times (sections 3-5, 8) | `syslog.4.gz` is the oldest rotation and is deleted at the next weekly rotation (~2026-12-06 00:01Z). Every parsed seed carries the tag `warm-lane-gc-sweep.sh`: dark-factory's own GC scripts did not run seeds in this window |
| pre-prune raw syslog | 11-01 00:02Z -> the gen.606 switch (11-01 07:04:25Z) | the "before" side | only **127 complete gen.605 seeds** (+1 cut by the extract start); every earlier raw extract (`/tmp/3190s`) is gone |
| sysstat (`/tmp/9616-evidence/sysstat/sa01..sa30`); the loop0 series 11-03 -> 11-08 is committed as `docs/notes/pruned-warm-base-seed-time-2026-12.loop0.tsv` | 11-03 -> 12-02 | section 7 | `HISTORY=28`: **no pre-prune sar survives**, and none for Nov 1-2 either (so no pre-prune `sar -r` memory series either) |
| `data/verify-logs/verify-runs.jsonl` (the verify ledger) | 2026-10-14 13:32Z -> now, 4,675 records | concurrent-verify counts (all sections); the whole-seed series (section 6) | see below |
| Round 5 saved tables (dark-factory `plans/3190-deep-canary-few-verifies-2026-10-29/seed-study/`: `ptab.txt`, `timeline.txt`, `final.txt`) | W39-W44 (to 10-30) | pre-prune context | derived tables only; raw extracts gone |
| `dark-factory-orchestrator.yaml` at window commits, `[orchestrator.merge_lane]` lines in `syslog.4.gz` (the 36 `build_chain` and `deep tip verify end` lines are committed as `docs/notes/pruned-warm-base-seed-time-2026-12.canary.txt`) | 11-01 -> 11-08 00:00Z | candidate 2 | only `syslog.4.gz` was searched, so nothing after 11-08 00:00Z and nothing before 11-01 |

Limits that bear on every number below:

- **Ledger.** It records only verifies that finalized. A verify killed by SIGKILL leaves no record, and a
  sandboxed agent's by-hand lane verify leaves none (`docs/notes/verify-instrumentation-ledger.md`, "Known
  gaps"). Concurrency counts are therefore a **lower bound**, and agent builds outside any verify are unobserved.
  The seed stamp (`lane_seed.seed`) carries no base generation and no clone split, and only seeds followed by a
  verify get one, so the ledger series is conditional on agent activity. All 1,187 stamped seeds are mode
  `fresh-checkout`.
- **Concurrency definition.** Runs of every role whose `[started_at, ended_at]` overlaps the clone interval:
  `c_mid` = runs live at the clone midpoint, `c_mean` = time-weighted mean number live over `[clone0, clone1]`.
  `m_mid`/`m_mean` count the `role: merge` runs only. `acq_ov` is the fraction of the clone interval covered by
  ledger seeds that are not sweep seeds (acquire-path seeds). The dark-factory sampler's `verify_concurrency`
  is not used (unreliable until dark_factory 7858 lands; still pending).
- **Entry counts.** gen.605 is taken as gen.602's 164,254. Evidence that this is fair: Round 5 saw units flat at
  22,409 -> 22,415 over 10-28..10-30, and the ledger's `fingerprint.units_total` p50 steps 22,438 (10-26 ->
  11-01 07:03Z) -> 10,891 (after), ratio 0.485 against 0.496 (it includes units written in the lane after the
  seed, so it corroborates but is not independent). gen.607..gen.659 have **no entry count**, so `ms_per_entry`
  is NA after gen.606. Only gen.658 and gen.659 survive on disk; each holds 107,996 entries by
  `find ... | wc -l` (+33% on gen.606 over four weeks, if gen.606 was counted the same way).
- **gen classification** is from the `target.gen.N` on the `Cloning` line, never from the clock. No gen.605 seed
  starts after 07:03Z, so the per-lane gen pin did not produce late stragglers in this window.
- **#9611 (B+F) has not landed** (still `pending`; so are #9520, #9615, #9712), so it contributed no load change.
- **Not controlled:** time of day on the primary contrast (the same-hours control addresses it), the
  unobserved agent load, and the many config changes in section 5.

## 3. Primary contrast: gen.605 vs gen.606

Before = gen.605 (n = 127); after = gen.606 (n = 1,265; Nov 1 07:04 -> Nov 2 13:56Z). Ratio = after/before of
medians, bootstrap 95% CI (10,000 resamples, `random.Random(9616)`), Mann-Whitney U two-sided p (normal
approximation, tie-corrected). **Inconclusive** = n < 10 on either side.

By `c_mid`:

| stratum | nB / nA | clone p50/p90 before | clone p50/p90 after | clone ratio [CI] (MWU p) | post p50 before -> after, ratio [CI] | ms/entry p50 before -> after |
|---|---|---|---|---|---|---|
| all | 127 / 1265 | 86.5 / 297.3 | 27.8 / 85.6 | **0.321** [0.251, 0.434] (5e-39) | 42.1 -> 34.4, 0.817 [0.729, 0.917] | 0.527 -> 0.341 |
| 0 | 1 / 24 | | | inconclusive | | |
| 1 | 16 / 597 | 83.3 / 233.9 | 27.6 / 87.4 | 0.331 [0.171, 0.691] (1e-5) | 59.5 -> 32.6, 0.548 [0.378, 1.219] | 0.507 -> 0.339 |
| 2 | 59 / 420 | 64.1 / 242.3 | 26.7 / 73.8 | 0.417 [0.271, 0.523] (7e-18) | 42.8 -> 33.8, 0.791 [0.656, 0.955] | 0.390 -> 0.328 |
| >=3 | 51 / 224 | 107.5 / 315.1 | 33.1 / 114.9 | 0.308 [0.229, 0.458] (8e-16) | 39.7 -> 40.7, **1.025** [0.857, 1.131] | 0.654 -> 0.406 |

By `c_mean` (floor):

| stratum | nB / nA | clone ratio [CI] | post ratio [CI] |
|---|---|---|---|
| [0,1) | 1 / 33 | inconclusive | |
| [1,2) | 22 / 607 | 0.329 [0.183, 0.638] | 0.749 [0.487, 1.199] |
| [2,3) | 64 / 413 | 0.365 [0.243, 0.486] | 0.770 [0.633, 0.910] |
| >=3 | 40 / 212 | 0.347 [0.244, 0.514] | 1.059 [0.887, 1.197] |

Reading:

- Every populated stratum has a clone ratio below 0.5 (0.31-0.42 by `c_mid`), and every CI excludes 1. The pooled
  and the `c_mid` >= 3 CIs exclude 0.496; the `c_mid` 1 and 2 CIs include it.
- ms/entry ratio = clone ratio / 0.496 in every row (both sides scale by a constant), so the `ms/entry` column
  is the same evidence on a per-entry scale: -35% pooled.
- The post-clone control **is flat where the clone fall is cleanest** (`c_mid` >= 3: 1.025) and **falls where
  load differs** (`c_mid` 1-2: 0.55-0.79). A flat post-clone time at an equal live-verify count says the load did
  not change in that cell, so the clone fall there is not a load effect.
- Post-clone phases are mostly independent of base entries. Per-phase p50 in the `c_mid` >= 3 stratum, gen.605
  -> gen.606 (from the syslog marks, section 9): stamp 2.3 -> 2.4 s, delta-touch 10.2 -> 11.2, relocate 13.0 ->
  13.2, relink 8.7 -> 9.8; only the sub-second `Invalidated` (0.5 -> 0.4) and `oldest` post-condition (0.6 ->
  0.3) halve. So the post-clone fall at `c_mid` 1-2 (stamp 3.0 -> 1.6, relocate 14.2 -> 11.0 at `c_mid` 2) is
  load relief, not file count.

Merge verify as a confounder. The ledger has a `merge`-role verify live at the clone midpoint for 66% of gen.605
seeds, 23% of gen.606 seeds and 21% of the control seeds. A merge verify is the heaviest verify, so an all-role
count does not equalise load. Cross-stratified (primary):

| cell | nB / nA | clone p50 before -> after | clone ratio [CI] | post ratio [CI] |
|---|---|---|---|---|
| merge idle | 43 / 974 | 71.4 -> 27.6 | 0.387 [0.243, 0.612] | 0.988 [0.769, 1.335] |
| merge live | 84 / 291 | 90.0 -> 28.4 | 0.316 [0.222, 0.440] | 0.840 [0.667, 0.974] |
| `c_mid` 2, merge idle | 25 / 299 | 58.4 -> 27.4 | 0.469 [0.243, 0.634] | 0.949 [0.760, 1.436] |
| `c_mid` 2, merge live | 34 / 121 | 65.9 -> 25.9 | 0.393 [0.178, 0.516] | 0.679 [0.478, 0.888] |
| `c_mid` >=3, merge live | 42 / 169 | 103.1 -> 31.5 | 0.306 [0.221, 0.460] | 0.996 [0.824, 1.097] |

(`c_mid` 1 cells and `c_mid` >=3 merge-idle have n < 10 on the before side: inconclusive.)

Load-adjusted estimate: OLS of `log(clone_s)` on a pruned-side dummy plus `c_mean` and `m_mean`, case bootstrap
(2,000 resamples, seed 9616). The pruned coefficient, exponentiated:

| contrast | clone | post (control) | clone / post | ms/entry (clone / 0.496) | P(clone/post >= 0.496) |
|---|---|---|---|---|---|
| gen.605 vs gen.606 | 0.372 [0.319, 0.434] | 0.836 [0.741, 0.940] | 0.445 [0.384, 0.519] | 0.749 [0.644, 0.875] | 0.083 |
| same-hours control (section 4) | 0.362 [0.302, 0.437] | 0.846 [0.740, 0.960] | 0.428 [0.361, 0.517] | 0.730 [0.608, 0.880] | 0.057 |
| `c_mid` >= 3 only | 0.341 [0.268, 0.431] | 0.972 [0.818, 1.139] | 0.351 [0.278, 0.450] | 0.688 [0.541, 0.869] | 0.003 |

Adding `acq_ov` or `log(1 + ndelta)` to the model leaves the pooled ratio at 0.372-0.373.

The `clone / post` column treats the post-clone ratio as a multiplicative load correction for clone time. That
holds only if clone and post-clone time respond to load equally (equal elasticity), which the data supports only
roughly, and in a direction that makes the column conservative. Pruned-era seeds (gen >= 606, to Nov 8), median
against the idle band (`c_mean` < 0.05: clone 9.3 s, post 7.8 s, 1,403 seeds): at `c_mean` [1,2) clone is x3.0 and
post x3.8; at [2,3) x3.4 and x4.1; at [3,4) x3.7 and x4.6; at >= 4 x3.7 and x5.3. Post-clone time is the more
load-elastic of the two, so a given load relief lowers post by more than it lowers clone, and dividing by the full
post ratio over-corrects: the true prune effect on clone is at or below the `clone / post` figure. These are
cross-sectional medians (idle seeds also come from different hours), so they indicate the direction rather than fix
the size. The cell where post is flat (`c_mid` >= 3, 0.97-1.03) needs no such assumption.

**Verdict for section 3.** Clone time per entry fell about 25-30% once load is adjusted, on top of the file-count
halving. That excess over proportional scaling is excluded as zero in the pooled load-adjusted estimate
(ms/entry CI [0.64, 0.88]) and, after the post-clone correction, only in the cleanest cell; the thin cells
cannot resolve it.

## 4. Same-hours control

gen.605, Nov 1 00:06-06:56Z (n = 127) against gen.606, Nov 2 00:02-07:03Z (n = 313; the gen switch to 607 came
at 13:57Z, so this is all gen.606). It removes a time-of-day difference but not the merge-verify difference
(merge verify live at 21% of the control's midpoints against 66%).

| stratum (`c_mid`) | nB / nA | clone ratio [CI] | post ratio [CI] |
|---|---|---|---|
| all | 127 / 313 | 0.299 [0.231, 0.404] | 0.751 [0.644, 0.850] |
| 1 | 16 / 159 | 0.262 [0.137, 0.560] | 0.464 [0.322, 1.025] |
| 2 | 59 / 81 | 0.421 [0.272, 0.541] | 0.638 [0.523, 0.821] |
| >=3 | 51 / 73 | 0.306 [0.220, 0.463] | 1.028 [0.857, 1.148] |

By `c_mean`: [1,2) 0.262 [0.146, 0.520]; [2,3) 0.367 [0.241, 0.489]; >=3 0.354 [0.240, 0.554]. Merge-idle 0.344
[0.213, 0.551] (43 / 246); merge-live 0.376 [0.251, 0.562] (84 / 67); `c_mid` >=3 merge-live 0.299 [0.211, 0.485]
(42 / 60). The control repeats the primary result in every cell; the restriction to the first 17 hours of
gen.606 (703 seeds) gives 0.327 [0.257, 0.443], so the primary result is not driven by later, different hours.

## 5. The task's 3-day window and the daily series to Nov 8

Window Nov 1 07:03Z -> Nov 4 07:03Z, every pruned-gen seed: n = 3,511, clone p50 24.4 s (p90 73.0), post p50
29.5 s, whole 57.1 s, mean concurrency 1.54; 16% of those seeds ran at zero live verifies. Loaded seeds only
(`c_mean` >= 0.05, n = 2,932): clone 27.1 s (p90 81.2), post 32.8 s, whole 62.1 s.

Daily series (UTC day of the clone start; Nov 8 stops at 17:29Z; Nov 1 mixes gen.605 and gen.606):

| day | n | gens | clone p50/p90 | post p50 | mean `c_mean` | **loaded-only** clone p50 | idle seeds (clone p50) |
|---|---|---|---|---|---|---|---|
| 11-01 | 829 | 605-606 | 31.9 / 121.8 | 35.0 | 1.71 | 32.6 | 22 (17.1) |
| 11-02 | 959 | 606-607 | 27.8 / 80.0 | 35.1 | 2.01 | 27.8 | 0 |
| 11-03 | 1020 | 607-611 | 27.3 / 85.2 | 32.7 | 1.99 | 27.1 | 17 (31.9) |
| 11-04 | 1749 | 611-617 | **13.2** / 44.7 | 12.9 | 0.97 | 24.5 | **728 (8.2)** |
| 11-05 | 955 | 617-620 | 31.0 / 89.3 | 31.7 | 1.85 | 31.0 | 0 |
| 11-06 | 784 | 620-625 | 38.8 / 129.7 | 34.5 | 2.07 | 38.8 | 0 |
| 11-07 | 1383 | 625 | **13.1** / 102.1 | 9.4 | 0.94 | 38.2 | **636 (10.1)** |
| 11-08 | 494 | 625-632 | 48.9 / 151.3 | 38.0 | 2.27 | 48.9 | 0 |

**The Nov 4 and Nov 7 anomalies are explained.** Both are runs of seeds with `c_mean` < 0.05 (no verify live in
the ledger): Nov 4 04:12-08:00Z (728 seeds, gen.611) and Nov 7 13:49-17:12Z (629 seeds, gen.625). In those hours
the sweep reseeded at 171-199 seeds per hour (typically 20-70 in loaded hours), clone p50 was 7.7-10.6 s and **post p50 also
fell to 7.7-8.5 s** (28-35 s elsewhere), which a generation effect would not do. Excluding them, the same days
read 24.5 s (Nov 4) and 38.2 s (Nov 7), in line with their neighbours. They dominate the daily median only
through their seed count. Not explained: why the sweep reseeds already-fresh lanes at ~3 per lane-hour when the
host is idle (a sweep-policy question, not examined here).

Trend inside the pruned era: loaded-only clone p50 climbs 24.5 (Nov 4) -> 31.0 -> 38.8 -> 38.2 -> 48.9 s
(Nov 8), from gen.611 to gen.632, while the mean live-verify count over those seeds reads 1.66, 1.85, 2.07, 1.73,
2.27. The concurrency count does not track the climb (Nov 7 is low on concurrency and high on clone time).
Entries per generation are unknown there, and gen.658 holds 107,996 entries, so the drift may be base growth;
that is not separable here.

Dated confounds that fall inside the windows (UTC):

- **11-01 07:07** `0ec834809d` (#9661): `warm-lane-gc` `_matches_glob` now splits the protect and lane lists
  with `read`. Four minutes after the gen.606 switch; the control (Nov 2) postdates it as well.
- **11-01 17:14** `c206b442e9`: the sccache Redis backend retired (verify keeps local-disk sccache).
- **11-02 18:24** `f8cdbf46ff`: `max_concurrent_tasks` 16, `git.spare_warm_lanes` 40, effective at the next
  redeploy (the redeploy time was not established).
- **11-04 12:59** merge queue operator-halted for the esc-7582-13 stale-warm-base heal; gen.612 follows at
  13:25. **13:02** `d972aacc26`: `psi_admission.runqueue_ratio` 4.0 -> 6.0.
- **11-08 17:29:33** `cfcb7e58ab`: task #9765 merged (the table ends there). The reboot around 11-14 is outside.

Pre-prune days (Round 5 `timeline.txt`, sweep seeds) for reference, clone p50: 28-35 s (09-26..10-07), 36-46 s
(10-08..10-14), 45-61 s (10-15..10-19), then 75 (10-20), 99, 140, 161, 154, 129 (10-21..10-25), 62 (10-26),
113, 126, 192, 135 s (10-27..10-30), at gen.596-602 with `ndelta` p50 245-768 from 10-22.

## 6. Ledger whole-seed series (the one multi-week per-seed source)

Whole seed = `seed.exited_at - seed.started_at`, first record per `seed_id`, `c_mid`-style stratum taken over the
whole-seed interval (`w_mid`). Rows: 659 (598 `ledger` rows, i.e. acquire-path seeds and any sweep seed outside the
syslog span, plus 61 `joined` to a syslog sweep seed within 10 s on the same lane). Seeds followed by a verify are sampled while agents work, so
this series never sees an idle host: it cannot show the Nov 4 or Nov 7 idle windows (Nov 7 reads 136 s).

| week | all n, p50 / p90 | `w_mid` 0 | 1 | 2 | >=3 | `units_total` p50 |
|---|---|---|---|---|---|---|
| W42 (10-14..10-18) | 122, 101 / 302 | 13, 58 / 268 | 62, 96 / 454 | 37, 113 / 197 | 10, 185 / 264 | 17,102 |
| W43 (10-19..10-25) | 172, 168 / 534 | 15, 79 / 131 | 61, 138 / 484 | 67, 194 / 556 | 29, 220 / 556 | 20,295 |
| W44a (10-26 .. 11-01 07:03, unpruned) | 159, 188 / 577 | 8, 39 / 94 | 62, 193 / 516 | 50, 147 / 512 | 39, 274 / 756 | 22,438 |
| W44b (11-01 07:03 .. 11-01 end, pruned) | 28, 64 / 157 | 1 | 14, 55 / 88 | 10, 85 / 180 | 3, 118 / 184 | 10,891 |
| W45 (11-02..11-08) | 178, 70 / 247 | 18, 16 / 30 | 56, 66 / 201 | 63, 80 / 318 | 41, 82 / 201 | 11,627 |

Round 5's sweep seeds, same weeks (clone and whole p50/p90, `ptab.txt` WEEK rows): W40 30.8/75 and 58.6/113;
W41 36.8/93 and 65.5/136; W42 44.2/136 and 75.1/191; W43 103.2/268 and 145.7/375; W44 118.6/341 and 164.1/459.
The ledger whole-seed p50 tracks the sweep whole-seed p50 on the way up (101 vs 75, 168 vs 146, 188 vs 164) and
sits 15-35% above it, consistent with its sampling under agent load. `units_total` steps down by 52% at the
prune boundary (23,181 on 10-31, 22,438 for W44a, 10,891 for W44b), read as a step.

Before/after across the boundary, whole seed, 10-26 00:00Z -> 11-01 07:03Z (n = 159) against 11-01 07:03Z ->
11-08 (n = 206): p50 188 -> 68 s, ratio **0.365** [0.297, 0.446], MWU p 4e-19. Per `w_mid`: 0: 39 -> 17,
0.441 [0.240, 0.518] (8 / 19, inconclusive); 1: 0.325 [0.268, 0.396] (62 / 70); 2: 0.547 [0.345, 0.939] (50 / 73);
>=3: 0.304 [0.204, 0.460] (39 / 44). By `w_mean`: 0.331, 0.514, 0.301 for the 1, 2 and >=3 bands. The
file-count-only expectation of 0.496 does not apply to whole-seed time (the post-clone ~35 s does not scale), so
read this as: whole-seed ratios of 0.30-0.55 by stratum sit in the same range as the clone ratios of section 3
(0.31-0.42), although a third of the whole seed does not scale with entries. W44a was also a worse week than the
seven hours of gen.605 on Nov 1 (Round 5's W44 clone p50 118.6 s against 86.5 s), which inflates the whole-seed
drop.

## 7. Device side (loop0)

Facts: `losetup -l` has `/dev/loop0` backed by `/media/leo/data_lv_1/leo/reify-warm-lanes.img`; `findmnt
/home/leo/src/warm-lanes` shows `/dev/loop0`, `xfs`, `rw,relatime,inode64,logbufs=8,logbsize=32k,noquota`. The
warm-lane pool, including the base generations, lives on that device.

**sysstat 12.6.1's `sar -d` records one combined `await` only** (columns tps, rkB/s, wkB/s, dkB/s, areq-sz,
aqu-sz, await, %util). There is no read await, so nothing below separates read from write latency.

Method: `xz -dc saNN.xz` to scratch, `LC_ALL=C TZ=UTC sar -d --dev=loop0 -f <file>` (November sar stamps are GMT =
UTC), 858 ten-minute samples 11-03 00:10 -> 11-08 23:50 (all committed as `docs/notes/pruned-warm-base-seed-time-2026-12.loop0.tsv`;
`t_end` is the epoch second of the sar stamp, the interval end). Bins as Round 5's `sarcorr.py.txt`: each seed to the
interval containing its clone midpoint (stamp = interval end), median clone per bin, same band edges as
`final.py.txt`. 774 bins and 4,961 loaded seeds (idle-host seeds excluded; including them changes only the two
highest-tps rows slightly). Pre-prune rows are Round 5's `final.txt` (about 1,200 bins; its extract ends 10-30 and its
start date is not recorded in the saved tables), so the comparison shows direction, not a controlled ratio.

Clone p50 by loop0 tps, all bins (bins, clone p50 s, median util %):

| tps band | pre-prune | pruned | clone ratio | util change |
|---|---|---|---|---|
| 0-2000 | 65, 633, 95 | 12, 244, 85 | 0.39 | -10 |
| 2000-3000 | 184, 370, 88 | 98, 69, 79 | 0.19 | -9 |
| 3000-4000 | 348, 208, 83 | 221, 46, 75 | 0.22 | -8 |
| 4000-5000 | 316, 165, 79 | 207, 39, 71 | 0.24 | -8 |
| 5000-7000 | 245, 97, 77 | 211, 33, 68 | 0.34 | -9 |
| 7000+ | 45, 47, 66 | 25, 21, 55 | 0.45 | -11 |

Clone p50 by loop0 write MB/s, bins with await < 100 ms (bins, clone p50, tps, util):

| write MB/s | pre-prune | pruned |
|---|---|---|
| 20-40 | 272, 203, 3901, 80 | 77, 63, 3661, 69 |
| 40-70 | 179, 157, 4196, 80 | 160, 35, 4525, 69 |
| 70-100 | 86, 300, 2877, 88 | 52, 42, 3784, 78 |
| 100-150 | 94, 465, 2322, 92 | 103, 52, 3093, 82 |
| 150+ | 6, 409, 2268, 94 | 13, 71, 2459, 87 |

Spearman of clone p50 with loop0 metrics, await < 100 ms bins (pre-prune n = 642, pruned n = 405): tps -0.72 ->
-0.39; read kB/s -0.44 -> 0.21; write kB/s 0.16 -> 0.06; aqu-sz 0.34 -> 0.19; await 0.58 -> 0.31; **%util 0.69 ->
0.65**. %util remains the best single predictor of clone time.

Answers: **util is lower at equal tps** (8-11 points in every band) and at equal write rate (7-11 points), and
the **clone p50 per bin falls about 2-5x** at equal tps (clone ratios 0.19-0.45 across the six bands; three of
them, 0-2000, 5000-7000 and 7000+ tps, fall less than 3x). Clones also generate loop0 traffic themselves (fewer files, fewer
metadata writes), so equal tps is not equal external load, and the pre-prune bins pool earlier weeks. The
direction agrees with section 3; the size is not comparable to it.

One device-side regime shift sits entirely inside the pruned era and was not diagnosed: loop0 await p50 is
3.6 ms on Nov 3 and 110-180 ms on Nov 4-7, with aqu-sz 263 -> 800-1,600; the change begins about 11-03 22:00Z
and peaks 11-04 04:00-08:00Z (aqu-sz ~1,700, util only 16-25%) while the sweep ran at 8 s per clone. Await is
therefore not a clean load measure across these days, and clone time does not follow it there.

## 8. The three candidates

**1. Loop-device saturation: consistent with the data; not separated from metadata-cache residency.** It
predicts ms/entry falls with fewer files, and shows at equal verify load. Observed: ms/entry -35% raw, -25% adjusted [-36%, -13%], -31% in the post-flat cell; clone
8-10 s at zero live verifies against 27-35 s at one to four (1,403 idle seeds; by `c_mean` band: [0, .05)
9.3 s, [1,2) 27.9, [2,3) 31.5, [3,4) 34.2, >=4 34.6); loop0 %util 8-11 points lower at equal tps. Not shown:
that the fall is super-linear in every cell (it is consistent with 0.496 where `c_mid` = 2 and no merge verify
is live), and the post-clone control fell 16% adjusted, so some of the headline is load relief. Idle comparison
across periods: the brief for this task quotes Round 5's 27-31 s idle clone on 10-26 (gen.596, entries not counted;
gen.602 held 164,254) against 9.3 s p50 idle at gen.611 and gen.625 (entries not counted): ratio ~0.3,
indicative only.

What these measurements cannot separate from saturation: **metadata-cache residency**. A tree of 81k entries is
likelier to stay in the host's dentry, inode and page cache while verify builds churn memory than one of 164k, and
that predicts the same two observations (a more-than-proportional fall in ms/entry that depends on load, and lower
loop0 %util at equal tps, because cached reads never reach the device). The pruned base was also cloned right after
it was built, when its metadata was hot. The same-hours control (gen.606 on Nov 2 00:02-07:03Z, 17-24 h after
the build) rules out freshness only; it does not rule out residency, which the smaller tree would keep. The one
memory series that survives (`sar -r`, 11-03 onward) has no pre-prune counterpart, so the data on disk cannot
test this; a test needs a controlled clone at fixed cache state, which this read-only task did not run. Read the
finding as "the fall exceeds the entry-count scaling and tracks device load", not as "the device is saturated".

**2. Deep-merge canary: refuted for this fall; not separable for the earlier rise.** It predicts no prune
effect. `merge_deep.chain_cap: 6` was committed at 2026-10-20T18:08:33Z (`349aa26775`), absent before it, and is
identical at `834ad55f1c` (10-31), `0ec834809d` (11-01 07:07), `d972aacc26` (11-04) and `cfcb7e58ab` (11-08).
Committed is not deployed, so the merge-lane log decides whether it ran. `build_chain` lines in
`[orchestrator.merge_lane]` (syslog.4, 11-01 -> 11-08 00:00Z, 22 lines; committed verbatim, with the 14 `deep tip
verify end` lines below, as `docs/notes/pruned-warm-base-seed-time-2026-12.canary.txt`):

| window | chain attempts | chains built (>0 links) |
|---|---|---|
| gen.605, 11-01 00:06-06:57 | 4 (`depth` 4-5, `reason=train_request`) | **0** |
| gen.606, 11-01 07:04 -> 11-02 13:57 | 2 | 2 (depth 1) |
| same-hours control, 11-02 00:02-07:03 | 0 | **0** |
| 3-day window | 4 | 4 |
| 11-04 07:03 -> 11-08 00:00 | 14 | 14 (to depth 5) |

The first built chain is 11-02 10:09Z; the 14 `deep tip verify end` lines (11 passed, 3 failed) run 11-02 -> 11-07,
seven on 11-07. The ledger's merge-role live count never exceeds 2 and reaches 2 for under 1% of the time in
any window (`>=1` live: 22% 10-14..10-20, 43% 10-20..10-26, 73% gen.605 window, 25% gen.606 window, 31% control,
45% 11-04..11-08). The canary was configured but **not exercised** in the gen.605 window or in the control
hours, and the control repeats the full effect (0.30-0.36), so the canary cannot account for it. The rise
over 10-20..10-30 predates every surviving raw extract and is not testable here.

**3. Base staleness: refuted for this fall; not separable for the earlier rise.** It predicts ms/entry tracks
`ndelta`/`ncand`, not entries. `ncand` is 754 in 126 of 127 gen.605 seeds and in all 1,265 gen.606 seeds; `nrel`
447 in both. `ndelta` p50 is 163 (p90 1,384) vs 193 (p90 1,461). Spearman of clone with `ndelta`: 0.15 in gen.605
(n = 127), 0.03 in gen.606 (n = 1,265); within `c_mid` strata -0.01 to 0.32. In gen.606 clone p50 is flat across
`ndelta` terciles (27.4, 28.3, 28.0 s), where post-clone time does track `ndelta` (rho 0.40-0.47), so the method
resolves a delta effect where there is one. At matched `ndelta` the ratio stays 0.39 [0.29, 0.51] (<100; 46 / 540), 0.22 [0.14, 0.75] (100-199; 21 / 115),
0.42 [0.25, 0.65] (200-299; 16 / 107), 0.23 [0.16, 0.46] (>=300; 44 / 503). Adding `log(1 + ndelta)` to the
adjusted model leaves 0.373. In gen.605 clone p50 does rise across `ndelta` terciles (67, 88, 122 s), but the rank
correlation is only 0.15 (n = 127), so a modest staleness contribution inside gen.605 is not excluded; it cannot
account for the 0.3-0.4 ratio, which holds in every `ndelta` band.

## 9. Method and reproduction

Evidence durability. `/tmp/9616-evidence` is **temporary**: this host's tmpfiles rule is `D /tmp 1777 root root
cmM:30d` and `/tmp` is on the root ext4 filesystem, so the directory is emptied at boot and anything untouched for
30 days is aged out. The originals are rotating away as well: `syslog.4.gz` is deleted at the next weekly
rotation (~2026-12-06 00:01Z), and sysstat `HISTORY=28` starts overwriting `sa03` (Nov 3) on 2026-12-03. The
sources that hold a section's numbers and cannot be re-derived once the originals are gone are therefore
committed beside the seeds TSV: the loop0 series (`...loop0.tsv`, 858 rows, section 7) and the merge-lane canary
lines (`...canary.txt`, 36 lines, section 8). Everything listed below is a record of how the numbers were made;
treat it as gone after the next reboot or 30 days, whichever comes first. The paragraph that starts "The seeds
TSV alone reproduces" says what that costs.

- `/tmp/9616-evidence/syslog/syslog.{4,3,2}.warm-lane-gc.log`, made with
  `zcat /var/log/syslog.N.gz | grep -a -E 'warm-lane-gc(-sweep)?\.sh\['` (status in `extract.status`, rc=0 for all
  three); `syslog4.mergelane.txt`, made with
  `zcat /var/log/syslog.4.gz | grep -a -E '\[orchestrator\.merge[a-z_.]*\]'` (201,715 lines);
  `phases.json` (parsed seeds).
- `/tmp/9616-evidence/sysstat/sa01..sa30` (`cp -p /var/log/sysstat/sa[0-9]*`); `sa03..sa20` are xz.
- `/tmp/9616-evidence/bin/` holds the analysis scripts (not committed: throwaway, and dark-factory's `.py.txt`
  precedent is not a reify convention). Host facts: `losetup -l`, `findmnt /home/leo/src/warm-lanes`,
  `find /home/leo/src/warm-lanes/base/target.gen.658 | wc -l` (and `.659`; 107,996 each).
- Not extracted: `/var/log/syslog.1` and the live syslog (Nov 22 onward), which the comparison does not use.

Round 5 scripts reused (dark-factory `plans/3190-deep-canary-few-verifies-2026-10-29/seed-study/`):
`phases.py.txt` (line regex, ANSI strip, `marks` table keyed by pid; an incomplete seed is flagged instead of
dropped, and the output path is an argument), `sarcorr.py.txt` (sar parse; bin by clone midpoint with
`k = int(m // 600 + 1) * 600`; the BST shift applies only before 10-25 and is not needed), `final.py.txt` (band
edges and the await < 100 ms filter), `timeline.py.txt` and `ptab.py.txt` (day and week tables), `ctx.py.txt`
(the ledger-run concurrency idea, generalised here to a midpoint count and a time-weighted mean).

How the TSV was built: parse the syslog seeds (start = the `pinned base gen` / `Cloning` line, end = `Warm lane
seeded`; `gen` from the `Cloning` line); `clone_s` = `Clone complete` - `Cloning`; `post_s` = `Warm lane seeded` -
`Clone complete`; `total_s` = `Warm lane seeded` - `seed-warm-lane.sh: base=`; `ndelta` from `Touched N git delta`;
`ncand`/`nrel` from `Relocated X of Y`; `nrelink` from `Relinked N`. A ledger seed (first record per `seed_id`)
joins a sweep seed on the same lane when its `exited_at` is within 10 s of `Warm lane seeded` (121 of 1,187
joined over 11-01 -> 11-22; 61 fall in the TSV window); the row is marked `joined`, with the ledger's `seed_id`,
`whole_s` and `units_total`. Rows kept: all gen <= 605 seeds; gen >= 606 seeds starting 2026-11-01 -> 2026-11-08
17:29:33Z; ledger seeds 2026-10-14 -> 2026-11-09 00:00Z. The file is 1.07 MB, just over the ~1 MB guideline, so no sweep rows were dropped.
This table was committed in two steps: `m_mid`/`m_mean` were added after the ledger showed the merge-verify
imbalance, with the shared columns unchanged.

TSV columns, empty = NA: `source` (`gc-sweep` | `ledger` | `joined`); `lane`; `gen`; `t_start`, `t_clone0`,
`t_clone1`, `t_end` (epoch s; for `ledger` rows `t_start`/`t_end` are the stamp's `started_at`/`exited_at`);
`clone_s`, `post_s`, `total_s` (log-derived); `ndelta`, `ncand`, `nrel`, `nrelink`; `entries` (164,254 for
gen <= 605, 81,459 for gen.606) and `ms_per_entry` (= 1000 `clone_s` / `entries`); `c_mid`, `c_mean` (all-role runs
over the clone interval); `m_mid`, `m_mean` (merge-role only); `acq_ov`; `seed_id`, `whole_s`, `units_total`
(ledger fields; `units_total` is the first record's `fingerprint.units_total`); `w_mid`, `w_mean` (all-role runs
over the whole-seed interval; populated for `ledger` and `joined` rows only).

`...loop0.tsv` columns: `t_end` (epoch s of the sar stamp, the interval end), `utc` (the same, as ISO-8601),
and loop0's `tps`, `rkB_s`, `wkB_s`, `dkB_s`, `aqu_sz`, `await_ms`, `util_pct` from `sar -d`, one row per ten
minutes. `...canary.txt` is the verbatim syslog lines (`grep -a -E '\[orchestrator\.merge_lane\] (build_chain:|Task
[0-9]+: deep tip verify end)'` over the `syslog4.mergelane.txt` extract of `syslog.4.gz`), unedited.

**The seeds TSV alone reproduces sections 3, 4, 5, 6 and 8's staleness and load-band numbers. With the loop0 TSV
it also reproduces the pruned-side columns of section 7 (the pre-prune columns are Round 5's `final.txt`, in
dark-factory), and the canary extract reproduces the section 8 canary table.** What still needs files that age
out with `/tmp/9616-evidence`: the per-phase breakdown in section 3 (the syslog marks for stamp, delta-touch,
relocate, relink, `Invalidated` and the `oldest` post-condition), the statement in section 2 that every parsed seed
carries the tag `warm-lane-gc-sweep.sh`, and the `syslog4.mergelane.txt` lines other than the 36 committed. The
merge-role live-time shares in section 8 and the ledger counts in section 2 need the ledger
(`data/verify-logs/verify-runs.jsonl`) and the dated confounds need git history. The primary contrast, as a minimal
stdlib recipe (run from the repo root; it prints the `all` and the three `c_mid` rows of the section 3 table,
12 s):

```python
import csv, random
rows = [r for r in csv.DictReader(open('docs/notes/pruned-warm-base-seed-time-2026-12.seeds.tsv'), delimiter='\t')
        if r['source'] != 'ledger']
before = [r for r in rows if int(r['gen']) <= 605]
after = [r for r in rows if int(r['gen']) == 606]
med = lambda xs: sorted(xs)[len(xs) // 2] if len(xs) % 2 else sum(sorted(xs)[len(xs) // 2 - 1:len(xs) // 2 + 1]) / 2
def ratio_ci(a, b, n=10000):
    rnd = random.Random(9616)
    out = sorted(med(rnd.choices(a, k=len(a))) / med(rnd.choices(b, k=len(b))) for _ in range(n))
    return med(a) / med(b), out[int(.025 * n)], out[int(.975 * n) - 1]
stratum = lambda r: min(int(r['c_mid']), 3)
for s in (None, 1, 2, 3):
    b = [float(r['clone_s']) for r in before if s is None or stratum(r) == s]
    a = [float(r['clone_s']) for r in after if s is None or stratum(r) == s]
    print(s, len(b), len(a), '%.3f [%.3f, %.3f]' % ratio_ci(a, b))
```

The pruned column of section 7's tps-band table, from the two TSVs alone (0.3 s; prints `774 4961`, then per band
the bins, clone p50 and median util: `0 12 244 85`, `2000 98 69 79`, `3000 221 46 75`, `4000 207 39 71`,
`5000 211 33 68`, `7000 25 21 55`):

```python
import csv, statistics, calendar, collections
d = 'docs/notes/pruned-warm-base-seed-time-2026-12'
loop0 = {int(r['t_end']): r for r in csv.DictReader(open(d + '.loop0.tsv'), delimiter='\t')}
t0 = calendar.timegm((2026, 11, 3, 0, 0, 0))
bins = collections.defaultdict(list)
for r in csv.DictReader(open(d + '.seeds.tsv'), delimiter='\t'):
    if r['source'] == 'ledger' or not r['clone_s'] or int(r['gen']) < 606: continue
    if float(r['t_clone0']) < t0 or float(r['c_mean']) < .05: continue
    mid = (float(r['t_clone0']) + float(r['t_clone1'])) / 2
    bins[int(mid // 600 + 1) * 600].append(float(r['clone_s']))
X = [(loop0[k], statistics.median(v)) for k, v in sorted(bins.items()) if k in loop0]
print(len(X), sum(len(v) for k, v in bins.items() if k in loop0))
for lo, hi in ((0, 2000), (2000, 3000), (3000, 4000), (4000, 5000), (5000, 7000), (7000, 1e9)):
    v = [x for x in X if lo <= float(x[0]['tps']) < hi]
    print(lo, len(v), round(statistics.median(c for _, c in v)), round(statistics.median(float(s['util_pct']) for s, _ in v)))
```

The canary table's counts: `grep -c 'build_chain:' ...canary.txt` is 22 and `grep -c 'deep tip verify end'` is 14
(`passed=True` on 11 of them).

Statistics: the Mann-Whitney p uses the normal approximation with tie and continuity correction. The adjusted
ratios solve the normal equations by Gaussian elimination and resample cases; a resample whose covariate is
constant is dropped. Stratum cells with n < 10 on either side are marked inconclusive wherever they appear.
Nothing here changes a script, unit or config.

## 10. Candidate follow-ups

Three observations from this note have no owner. Each is work, not a finding of this measurement, and none was
started here (the brief was read-only):

- **Per-generation entry count and a base-generation field in the ledger seed stamp.** Without a count of entries
  at refresh time, `ms_per_entry` is NA after gen.606, and the seed stamp (`lane_seed.seed`) carries no base
  generation and no clone split, so a later re-measurement cannot be stratified by generation. This is the
  precondition for repeating this experiment on any later generation (section 2; the gen.658/659 count of 107,996
  was taken by hand).
- **Undiagnosed loop0 regime shift from 11-03 22:00Z** (section 7): await p50 3.6 ms -> 110-180 ms, aqu-sz 263 ->
  800-1,600, `%util` only 16-25% at the peak, reverting by Nov 8 (await p50 6.1 ms). It sits entirely inside the
  pruned era, and await is not a clean load measure across those days.
- **The sweep reseeds already-fresh lanes at about 3 per lane-hour when the host is idle** (171-199 seeds an hour,
  against 20-70 in loaded hours; section 5). It is a sweep-policy question that was not examined, and it adds
  device traffic whenever the host is quiet.
