#!/usr/bin/env bash
# tests/infra/run_all.sh — discovers and runs all test_*.sh files.
#
# Usage: run_all.sh [--scope host-infra] [INFRA_DIR]
#
#   INFRA_DIR  Directory to search for test_*.sh files.
#              Defaults to the directory containing this script.
#   --scope host-infra
#              Run EXACTLY the declared `host-exclusive` bucket (H1 manifest)
#              -- the INVERSE of the REIFY_RUN_ALL_EXCLUDE_HOST_INFRA
#              exclusion knob documented below -- serially in the foreground,
#              under the H8 Lane-X single-flight flock
#              (scripts/lib_lane_x_flock.sh). This is task H9
#              (docs/prds/run-all-host-infra-partition.md): the off-hot-path
#              executor of the host-exclusive set. Deliberately IGNORES
#              REIFY_RUN_ALL_EXCLUDE_HOST_INFRA -- the knob that moves
#              host-exclusive off the hot path must not also suppress the
#              runner meant to catch it off-path. Any other --scope value
#              (or a --scope flag with no value) is a usage error (exit 64).
#              With no --scope, behavior is unchanged (pool/legacy below).
#
# Auto-discovery: classification_discovered_set (run-all-classification-lib.sh)
# is the only discovery predicate -- regular files matching test_*.sh in
# INFRA_DIR, minus test_helpers.sh (a shared library), LC_ALL=C sorted. Each
# is run as a subshell invocation. The member subset, the H3 exclusion and the
# host-infra bucket are filters over its output, never predicates of their own.
#
# Output: After the "=== Summary: N discovered, M failed ===" line, if any
# tests failed, two lines are emitted:
#   "=== FAILED: <space-separated names> ===" — human-readable failure summary
#     so the tail of captured merge-gate output is attributable without re-running.
#   "FAILED <space-separated names>" — bare classifier marker that matches the
#     dark-factory verify.py `^FAILED\s` -> test_failure regex (pattern #7b),
#     checked before pattern #10 `tree-sitter generate` -> tree_sitter_generate_error.
#     Without this marker a pure infra-suite failure falls through to
#     tree_sitter_generate_error, triggering a thrash-escalating L1 merge
#     escalation; with it the failure is reclassified as test_failure and handled
#     by the normal debugger path.
#
# Phase log: each phase prints a start line and an end line on stderr, so a
# run killed mid-phase shows which phase it was in and for how long:
#   "INFO: run_all.sh phase <id> (<name>) start: members=<n>"
#   "INFO: run_all.sh phase <id> (<name>) end: members=<n> elapsed_s=<s>"
# and Phase 2.5 prints "INFO: run_all.sh phase 2.5 (retry) retrying:
# member=<name>" as each retry starts. The pool branch runs phase 1 (pool),
# 2 (serial), 2.5 (retry) and 3 (report); each serial-only branch runs one
# phase 2 (serial). <n> counts the members the phase runs (Phase 3: the
# members it reports); <s> is whole seconds, or `unknown` when the clock gave
# none. A TERM that lands while a phase is open adds "=== INTERRUPTED in
# phase <id> (<name>): members=<n> elapsed_s=<s> ===" to stdout, directly
# after the interrupted Summary line, and a member that was still running adds
# "=== IN-FLIGHT/HUNG: <names> ===" before the FAILED lines.
#
# Exits 0 if all discovered tests pass (or none are found), 1 if any fail.
#
# Worktree-removal interruption (task #5261, W4e): if this suite's own
# INFRA_DIR is removed out from under it mid-run (e.g. the _merge-verify
# worktree gutted by a restart), run_all.sh emits a SINGLE line-anchored
# "=== INTERRUPTED (worktree removed) ===" marker to stdout and exits 99
# instead of letting each already-discovered member fail individually with
# "No such file or directory" (rc 127). 99 is distinct from every other
# exit code this script/its envelope uses (0 pass, 1 fail, 64 usage, 75 H9
# flock contention, 124 timeout, 127 not-found, 128+n signals) so
# dark-factory's ENV_TRANSIENT classifier can key off it directly instead of
# misreading a gutted worktree as N test failures. This self-check is
# strictly additive: it is only "armed" (able to fire at all) when
# INFRA_DIR held this script's own run_all.sh at STARTUP -- true only for a
# real no-arg `bash run_all.sh` invocation, never for a test fixture whose
# INFRA_DIR points at a synthetic temp dir. See _ra_interrupt_if_worktree_gone
# below.
#
# Concurrent hermetic pool (H2, task 4924): the `pool`-bucket tests (as
# classified by tests/infra/run-all-classification.manifest, H1 task 4921)
# run concurrently under a host-global counting semaphore + a soft PSI gate.
# The `intra-run-serial` and `host-exclusive` buckets, and any UNCLASSIFIED
# test (fail-safe), run serially in a disjoint phase -- they never overlap
# the concurrent pool within a single run_all.sh invocation. Per-test output
# is buffered and replayed in discovered (sorted) order so the exact output
# contract above (headers/RESULT/Summary/FAILED) is unaffected by which tests
# finish first. The pool starts its members heaviest first, by the expected
# durations in INFRA_DIR/run-all-spawn-weights.manifest
# (run-all-spawn-order-lib.sh); unweighted members start after them, in
# discovered order. Start order never changes a verdict or the replay order.
# The pool activates only when its substrate (slot-acquire lib,
# cpu-admit lib, load-tolerance lib, flock) is present; otherwise run_all.sh
# falls back to the legacy fully-serial loop over the same members.
#
# Partition diagnostic guard (task #5123, esc-5080-9): a scoped ERR trap
# wraps the pool path's partition -> workdir-setup block (before Phase 1
# spawns anything; discovery itself runs once, above the branch chain, outside
# the trap) so a failure there prints an actionable
# `ERROR: run_all.sh pool: ...` diagnostic -- failing command, exit code,
# loadavg, PSI avg10 -- instead of dying silently right after the `INFO:
# run_all.sh pool: N=` line, then re-raises the same exit code. See
# _ra_discovery_diag below.
#
# Knobs:
#   REIFY_RUN_ALL_POOL_CONCURRENCY  N (default: max(1, nproc/2); never a
#                                   frozen host-baked count -- resolved at
#                                   runtime; never load-reduced, esc-4000-39)
#   REIFY_RUN_ALL_POOL_LOCK         semaphore lock base path
#                                   (default /tmp/reify-run-all-pool-$(id -u).lock)
#                                   -- a FIXED host-global path, independent of
#                                   TMPDIR, so a caller-private TMPDIR (a common
#                                   per-lane isolation pattern) cannot fork the
#                                   lock namespace (task 5145).
#   REIFY_RUN_ALL_POOL_WAIT         slot_acquire deadline seconds (default
#                                   1800; soft -- admits unslotted on timeout).
#                                   Must be a positive integer; slot_acquire's
#                                   own "unlimited" no-deadline sentinel is
#                                   REJECTED here (exit 64) -- honoring it
#                                   would let a wedged/over-subscribed pool
#                                   semaphore block run_all.sh indefinitely,
#                                   defeating the pool's never-hang contract.
#   REIFY_RUN_ALL_MEMBER_TIMEOUT    per-member wall-clock budget, seconds
#                                   (default 1200; task 9441). Applies on
#                                   EVERY path. A member still running at its
#                                   budget is TERMed together with its whole
#                                   process group, is recorded as FAILED with
#                                   a `MEMBER_TIMEOUT FAIL member=<name>
#                                   budget_s=<B> elapsed_s=<E> rc=<rc>` line
#                                   in its output and FAILED-DETAIL block, is
#                                   named by an `ERROR: run_all.sh: member
#                                   <name> exceeded ...` line on stderr, and is
#                                   never retried. Mechanism:
#                                   run-all-member-budget-lib.sh.
#                                   Bounds ONE member, not the run: sized so
#                                   that one member's POOL_WAIT + budget +
#                                   grace (1800 + 1200 + 30) stays inside
#                                   verify.sh's 60m merge envelope, so a single
#                                   stuck member ends as a named FAILED rather
#                                   than the envelope's anonymous INTERRUPTED.
#                                   The serial phases run members one after
#                                   another, so two slow members there (or a
#                                   slow pool member and a slow serial one) can
#                                   still reach the envelope.
#                                   Must be a positive integer (exit 64
#                                   otherwise; a leading zero is decimal);
#                                   there is no "unlimited".
#   REIFY_RUN_ALL_MEMBER_KILL_GRACE seconds between that TERM and a KILL of
#                                   whatever in the member's group survived it
#                                   (default 30). Must be a positive integer
#                                   (exit 64 otherwise). The member's own
#                                   timeout process counts the grace and sends
#                                   the KILL, so it lands even when run_all is
#                                   gone by then. With the default it lands
#                                   before the merge envelope's --kill-after
#                                   (60) KILLs run_all; a larger grace works,
#                                   but a member that ignores TERM then
#                                   outlives run_all by the difference.
#   REIFY_RUN_ALL_POOL_PSI_PROC_PATH   PSI source (default /proc/pressure/cpu)
#   REIFY_RUN_ALL_POOL_PSI_THRESHOLD   avg10 ceiling (default 85; soft)
#   REIFY_RUN_ALL_POOL_PSI_ATTEMPTS    load_tolerant_attempts base (default 3)
#   REIFY_RUN_ALL_POOL_PSI_DISABLE     set to 1 to disable the PSI gate
#   REIFY_RUN_ALL_POOL_DISABLE         set to 1 to force the legacy all-serial
#                                      fallback (break-glass)
#   REIFY_RUN_ALL_EXCLUDE_HOST_INFRA   set to EXACTLY "1" to exclude the
#                                      `host-exclusive` bucket (H1 manifest)
#                                      from discovery entirely (H3 flip-seam,
#                                      task 4925). Any other value (unset/
#                                      empty/"0"/garbage) runs the full
#                                      discovered set unchanged -- default 0,
#                                      strictly additive on landing.
#   REIFY_RUN_ALL_MEMBER_SUBSET        Space-delimited test_*.sh basenames
#                                      (task #5288; PRD verify-retry-failed-
#                                      only.md task beta, Sec 4.2/8). When
#                                      non-empty, run_all.sh runs ONLY the
#                                      named members -- a dedicated serial
#                                      branch on the serial stream runner
#                                      (_ra_run_serial_member), single
#                                      attempt each (no
#                                      internal deflake retry: the subset run
#                                      IS dark-factory's retry). Every OTHER
#                                      discovered member is reported skipped
#                                      ("--- Skipped (member-subset): <n> ---"
#                                      / "RESULT: SKIP (<n>)") -- acknowledged,
#                                      never invoked, never counted as a
#                                      failure; the skipped count surfaces on
#                                      the Summary line as "N member-subset-
#                                      skipped". A name in the knob not found
#                                      in INFRA_DIR emits a loud stderr
#                                      WARNING and is ignored (not a
#                                      failure). Unset/empty/whitespace-only
#                                      runs the FULL discovered set unchanged
#                                      (additive default, mirrors
#                                      EXCLUDE_HOST_INFRA's DA1 ethos) -- a
#                                      malformed knob must never silently run
#                                      zero tests. Set by dark-factory on a
#                                      merge-gate retry (D2), never by
#                                      default.
#   REIFY_RUN_ALL_SUBSET_COUNT_ONLY   set to EXACTLY "1" for a hermetic,
#                                      NO-EXECUTION count-only probe (task
#                                      5373): count the discovered members
#                                      (classification_discovered_set) that
#                                      REIFY_RUN_ALL_MEMBER_SUBSET names,
#                                      print a single machine token
#                                      "@@REIFY_RUN_ALL_SUBSET_MATCHED=<n>@@"
#                                      to stdout, and exit 0 BEFORE running any
#                                      member. Forked by verify.sh at plan-
#                                      build time so its honest failed_only
#                                      retry marker reports the POST-validation
#                                      matched count -- a stale/renamed
#                                      basename that would be dropped (see
#                                      MEMBER_SUBSET's not-found WARNING above)
#                                      never inflates it -- while staying
#                                      hermetic enough to keep the
#                                      --print-plan oracle valid (NO tests
#                                      run). Any other value (unset/empty/"0"/
#                                      garbage) leaves the normal run paths
#                                      unchanged (default off).
#   REIFY_RUN_ALL_POOL_FORK_FAIL_MEMBER   fault-injection seam (task #5129):
#                                      when set to a pool-bucket member's
#                                      basename, that ONE member is degraded
#                                      to a failure instead of spawned (see
#                                      _h2_degrade_member) -- the suite still
#                                      completes with the normal Summary/
#                                      FAILED contract. Empirically, a real
#                                      fork() EAGAIN is uncatchable/fatal in
#                                      bash (exit 254 even under `set +e`), so
#                                      this seam is how the graceful-degrade
#                                      path is exercised deterministically;
#                                      the `wait -n` worker-pool throttle
#                                      above is the actual fork-storm defense.
#                                      Unset by default -- test-only, never
#                                      set in normal operation.
#   REIFY_RUN_ALL_PROGRESS_SECS        Phase-1 single-writer progress-heartbeat
#                                      cadence in seconds (task #5130; default
#                                      30, mirrors REIFY_CLOCK_HEARTBEAT_SECS).
#                                      A background printer emits `INFO:
#                                      run_all.sh pool progress: X/Y complete,
#                                      elapsed Ns` on stderr at this cadence
#                                      (sleeps-FIRST -- a pool finishing under
#                                      one interval stays silent) so a
#                                      contended/slow pool is attributable on
#                                      the live stream instead of a fully
#                                      buffered black box. Pure observability,
#                                      strictly additive (INV-4): a malformed
#                                      value fails OPEN to 30 rather than
#                                      exiting, unlike the load-bearing knobs
#                                      above.
#   REIFY_RUN_ALL_FLAKY_LEDGER         Path to the durable append-only JSONL
#                                      FLAKY ledger (task #5142; default
#                                      $_H2_REPO_ROOT/data/verify-logs/
#                                      flaky-ledger.jsonl, git-ignored).
#                                      Every `=== FLAKY (passed on serial
#                                      retry) ===` emission (Phase 2.5
#                                      deflake above) appends one JSON line
#                                      {ts,test,role,task,branch,run_id} here,
#                                      crash-safely (flock). Pure
#                                      observability, strictly additive
#                                      (INV-4): a missing jq/flock or an
#                                      unwritable path silently no-ops rather
#                                      than exiting -- see
#                                      _ra_flaky_ledger_append.
#   REIFY_RUN_ALL_FLAKY_LEDGER_DISABLE Set to 1 to disable the FLAKY ledger
#                                      entirely (break-glass; default unset).
#   REIFY_RUN_ALL_FLAKY_CHRONIC_N      Chronic-offender WARNING threshold
#                                      (task #5142; default 3). Once a pool
#                                      member appears in >=N of the last
#                                      REIFY_RUN_ALL_FLAKY_CHRONIC_M distinct
#                                      recorded runs in the FLAKY ledger, a
#                                      loud `WARNING: chronic flaky member
#                                      ...` line fires on stderr (see
#                                      _ra_flaky_chronic_check). Pure
#                                      observability, strictly additive
#                                      (INV-4): does NOT hard-fail the run --
#                                      that policy is deliberately deferred
#                                      to Leo (2026-07-08 flakiness survey).
#                                      A malformed value fails OPEN to 3.
#   REIFY_RUN_ALL_FLAKY_CHRONIC_M      Chronic-offender scan window: the
#                                      number of most-recent DISTINCT
#                                      recorded run_ids to consider (task
#                                      #5142; default 20). A malformed value
#                                      fails OPEN to 20.
#   REIFY_RUN_ALL_TIMING_OUT           Path of a file that receives a copy of
#                                      this run's event records, through
#                                      lib_event_log.sh's EVENT_LOG_COPY_TO
#                                      sink (task 9309). Consumed and UNSET
#                                      at startup, and the copy sink is never
#                                      exported, so no member inherits
#                                      either. Silent and fail-open. Schema:
#                                      tests/infra/README.md "Verify event
#                                      channel"; the ledger's fold of it:
#                                      docs/notes/verify-instrumentation-ledger.md.
#   REIFY_VERIFY_EVENT_LOG             Path of the verify-tree JSON-lines
#                                      event channel, exported by dark-factory
#                                      per verify invocation (task 8685). This
#                                      run appends its run_start,
#                                      member_start, member_finish and
#                                      run_finish records; every member runs
#                                      with it UNSET (C4). Inert when unset.
#                                      Schema: tests/infra/README.md "Verify
#                                      event channel".

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# ---------------------------------------------------------------------------
# Git repository-environment scrub (task #7106).
#
# The defect, its measurement and the variable list live in ONE place —
# scripts/lib_git_env_scrub.sh's header — and are deliberately NOT restated
# here; only this site's own reasoning is.
#
# Sourced HERE, at the top, rather than beside the pool wiring it was first
# written for: run_all.sh makes SEVEN repo-targeting `git -C` calls of its OWN
# (the flaky ledger's branch read, and the content-skip engine's toplevel /
# diff / status / HEAD reads), and every one of them is the same `git -C is
# outranked` class. The skip engine in particular is gated on
# _RA_INBOUND_ROLE=merge — i.e. it runs ONLY under the hook environment that
# actually exports GIT_INDEX_FILE — and `git status` both reads and (stat-cache
# refresh) can WRITE the index that variable names. Sourcing before every git
# call site, rather than merely before the member spawns, is what makes the
# helper reachable from all of them by construction.
#
# UNCONDITIONAL and hard-required (never fail-open): the legacy all-serial
# fallback path spawns members too, and a silently-absent scrub is the exact
# defect this closes. run_all.sh is always invoked as $SCRIPT_DIR/run_all.sh
# from the real tests/infra (only INFRA_DIR is ever redirected at a fixture),
# so this path always resolves — deliberately derived from SCRIPT_DIR rather
# than $_H2_REPO_ROOT, which is not resolved until much further down.
# ---------------------------------------------------------------------------
_RA_GIT_ENV_SCRUB_LIB="$SCRIPT_DIR/../../scripts/lib_git_env_scrub.sh"
if [ ! -f "$_RA_GIT_ENV_SCRUB_LIB" ]; then
    echo "run_all.sh: ERROR — scripts/lib_git_env_scrub.sh not found at $_RA_GIT_ENV_SCRUB_LIB" >&2
    exit 1
fi
# shellcheck source=scripts/lib_git_env_scrub.sh
source "$_RA_GIT_ENV_SCRUB_LIB"

# ---------------------------------------------------------------------------
# Verify event channel encoder (task 8685): this run's run_start,
# member_start, member_finish and run_finish records go to
# REIFY_VERIFY_EVENT_LOG through it.
# Hard-required and unconditional for the scrub's reason above: every branch
# writes records, legacy included, which never sources lib_slot_acquire.sh.
# The lib's own source guard makes the pool path's transitive source a no-op.
# ---------------------------------------------------------------------------
_RA_EVENT_LOG_LIB="$SCRIPT_DIR/../../scripts/lib_event_log.sh"
if [ ! -f "$_RA_EVENT_LOG_LIB" ]; then
    echo "run_all.sh: ERROR — scripts/lib_event_log.sh not found at $_RA_EVENT_LOG_LIB" >&2
    exit 1
fi
# shellcheck source=scripts/lib_event_log.sh
source "$_RA_EVENT_LOG_LIB"

# ---------------------------------------------------------------------------
# Per-member budget (task 9441): member_budget_run spawns each member under
# its REIFY_RUN_ALL_MEMBER_TIMEOUT, and member_budget_exceeded attributes a
# timeout. Hard-required for the scrub's reason above: every branch spawns
# members.
# ---------------------------------------------------------------------------
_RA_MEMBER_BUDGET_LIB="$SCRIPT_DIR/run-all-member-budget-lib.sh"
if [ ! -f "$_RA_MEMBER_BUDGET_LIB" ]; then
    echo "run_all.sh: ERROR — tests/infra/run-all-member-budget-lib.sh not found at $_RA_MEMBER_BUDGET_LIB" >&2
    exit 1
fi
# shellcheck source=tests/infra/run-all-member-budget-lib.sh
source "$_RA_MEMBER_BUDGET_LIB"

# ---------------------------------------------------------------------------
# Per-member TMPDIR (task 10372): member_tmpdir_run gives each member a private
# TMPDIR, removed when the member exits unless a process it left behind still
# has it as TMPDIR, and member_tmpdir_reap removes the ones a killed run, or such
# a process, left behind. Hard-required for the scrub's reason above: every
# branch spawns members.
# ---------------------------------------------------------------------------
_RA_MEMBER_TMPDIR_LIB="$SCRIPT_DIR/run-all-member-tmpdir-lib.sh"
if [ ! -f "$_RA_MEMBER_TMPDIR_LIB" ]; then
    echo "run_all.sh: ERROR — tests/infra/run-all-member-tmpdir-lib.sh not found at $_RA_MEMBER_TMPDIR_LIB" >&2
    exit 1
fi
# shellcheck source=tests/infra/run-all-member-tmpdir-lib.sh
source "$_RA_MEMBER_TMPDIR_LIB"

# Per-run identifier for the FLAKY ledger (task #5142): stamps every ledger
# line so the chronic-offender scan (_ra_flaky_chronic_check) can window
# over "the last M DISTINCT runs" exactly, even though a single run can
# flag multiple members (one ledger line each). EPOCHSECONDS (bash 5.0+)
# falls back to `date +%s` for portability; $$ disambiguates two runs that
# start in the same second.
_RA_RUN_ID="${EPOCHSECONDS:-$(date +%s)}-$$"

# Arg parsing: an optional `--scope <val>` / `--scope=<val>` flag plus one
# optional positional INFRA_DIR (order-independent). An unrecognized flag
# exits 64 (usage error) rather than being silently mis-parsed as INFRA_DIR,
# mirroring the REIFY_RUN_ALL_POOL_* validation idiom used below.
SCOPE=""
INFRA_DIR=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --scope=*)
            SCOPE="${1#--scope=}"
            shift
            ;;
        --scope)
            if [ "$#" -lt 2 ]; then
                echo "ERROR: run_all.sh: --scope requires a value" >&2
                exit 64
            fi
            SCOPE="$2"
            shift 2
            ;;
        --*)
            echo "ERROR: run_all.sh: unknown option '$1'" >&2
            exit 64
            ;;
        *)
            INFRA_DIR="$1"
            shift
            ;;
    esac
done
INFRA_DIR="${INFRA_DIR:-$SCRIPT_DIR}"

EVENT_LOG_COPY_TO="${REIFY_RUN_ALL_TIMING_OUT:-}"
export -n EVENT_LOG_COPY_TO
unset REIFY_RUN_ALL_TIMING_OUT

# --scope value validation: empty (default) selects the unchanged pool/legacy
# behavior below; "host-infra" selects the H9 branch; any other non-empty
# value is a usage error (exit 64), mirroring the REIFY_RUN_ALL_POOL_*
# validation style elsewhere in this script rather than silently falling
# through to the default full run.
case "$SCOPE" in
    ''|host-infra) ;;
    *)
        echo "ERROR: run_all.sh: --scope must be 'host-infra' (got '${SCOPE}')" >&2
        exit 64
        ;;
esac

# Hermetic-harness isolation: normalize DF_VERIFY_ROLE to 'task' for the whole
# suite run. The dark-factory post-merge gate stamps DF_VERIFY_ROLE=merge and
# runs the infra suites as one of its plan lines (verify.sh: bash run_all.sh),
# so without this every child inherits role=merge. Several suites
# (test_verify_throughput.sh, test_verify_scope.sh, test_scope_boundary.sh,
# test_verify_gui_feature_check.sh) are meta-tests that drive their own hermetic
# `verify.sh --scope branch/staged --print-plan` fixtures to assert narrowing
# behavior; under an inherited role=merge, verify.sh's contract-C2 guard
# ("merge gate never narrows") force-rewrites their scope to 'all', collapsing
# every scope=branch assertion (observed: throughput 24/14, scope 72/33).
# Pinning role=task here makes the meta-tests hermetic. Suites that deliberately
# exercise merge-role behavior set `DF_VERIFY_ROLE=merge` inline per command,
# and that per-command assignment still overrides this exported default.
#
# FLAKY ledger (task #5142): snapshot the INBOUND role before normalizing it
# below -- from this line on DF_VERIFY_ROLE is always "task", so the
# meaningful merge-vs-task/branch signal for ledger triage only exists here.
_RA_INBOUND_ROLE="${DF_VERIFY_ROLE:-unknown}"
export DF_VERIFY_ROLE=task

# Chokepoint containment for the sweep-gated release-pass delta skip (task
# #5280 ζ, merge-gate-riders K4/K5; esc-5280-6 design ruling). Activation wires
# REIFY_RELEASE_DELTA_SKIP=1 into the orchestrator verify_env, which exports it
# into the WHOLE merge-gate verify.sh process tree — including this pool. The
# knob is meant to be consulted exactly ONCE, by the top-level merge verify at
# plan-build time (verify.sh's `_RELEASE_DELTA_SKIP` decision, under its
# "Delta-conditional release-pass skip" header), and its decision is already
# baked into the frozen PLAN before any plan line (this run_all.sh launch
# included) executes. But pool members that re-assert `DF_VERIFY_ROLE=merge`
# inline to drive their own hermetic `verify.sh --print-plan` fixtures
# (test_verify_scope.sh MG-B5, test_verify_role_prio.sh C1, and the
# occt/release/semaphore plan-shape meta-tests) would otherwise inherit the
# ambient knob and see the release pass wrongly suppressed on a delta-clean
# fixture — turning the merge gate RED on every delta-clean merge. Neutralize
# it here for all members, exactly mirroring the DF_VERIFY_ROLE=task
# normalization above (K4: "never ambient in the pool"). Members that
# legitimately need the knob (the knob's own drift test) set it inline per
# command, and that per-command assignment still overrides this.
export REIFY_RELEASE_DELTA_SKIP=0

# The orchestrator unit exports the live leak-status oracle for its own loops
# (deploy/systemd/orchestrator-reify.service.d/warm-lane.conf); a member wanting one
# passes --status-cmd with a stub. Ledger row: tests/infra/run-all-ambient-vars.manifest.
unset REIFY_LANE_LEAK_STATUS_CMD

# Worktree-removal self-check "armed" gate (task #5261, W4e). The merge
# suite runs `bash run_all.sh` with NO positional arg, so INFRA_DIR ==
# SCRIPT_DIR and $INFRA_DIR/run_all.sh IS the running script -- present at
# startup, gone if the worktree is later removed mid-run. Capturing presence
# ONCE, here, makes the check strictly additive: every existing/other test
# fixture points INFRA_DIR at a temp dir that never contained run_all.sh, so
# those runs are NEVER armed and _ra_worktree_gone (below) stays completely
# inert for them -- only a run whose INFRA_DIR held run_all.sh at start and
# lost it mid-run can ever trip it.
_RA_SELFCHECK_SENTINEL="$INFRA_DIR/run_all.sh"
_RA_SELFCHECK_ARMED=0
[ -e "$_RA_SELFCHECK_SENTINEL" ] && _RA_SELFCHECK_ARMED=1
# Distinct from every exit code run_all.sh/its envelope already uses (0
# pass, 1 any-fail, 64 usage, 75 H9 flock contention, 124 GNU-timeout, 127
# command-not-found, 128+n signals incl. 143 SIGTERM) -- gives dark-factory's
# ENV_TRANSIENT classifier a clean numeric anchor alongside the marker line.
_RA_INTERRUPTED_EXIT_CODE=99

# ---------------------------------------------------------------------------
# Clock-marker sanitizer for re-emitted infra-test output (task 4998, esc-4791-52).
#
# dark-factory's clock-stop verify-timeout parser (verify.py _match_clock_marker,
# dark_factory:1916) scans the STREAMED verify output for the
# @@REIFY_CLOCK_{STOP,HEARTBEAT,START}@@ markers to pause/resume its wall-clock
# budget and to run its 180s heartbeat-idle backstop. run_all.sh is a TEST RUNNER:
# it performs NO real admission wait, so it must never surface a LIVE clock marker.
# But the infra tests it drives (test_cpu_admit.sh, test_psi_gate.sh,
# test_clock_stop.sh, test_verify_semaphore_e2e.sh, ...) legitimately QUOTE these
# tokens in PASS/FAIL assertion text ("... stderr contains @@REIFY_CLOCK_STOP@@ ...")
# and emit a few as fixtures. Because run_all captures each test's output and
# re-emits it verbatim, those tokens reached DF's stream, where its (historically
# substring-based) matcher misread them as REAL STOP/START transitions — leaving
# DF's state machine wrongly STOPPED going into the heavy `cargo nextest run
# --workspace` compile. A >180s silent native-kernel (OCCT/gmsh/manifold/openvdb)
# link gap then tripped the heartbeat-idle backstop and false-killed a healthy,
# code-complete compile (esc-4791-52 / 4655 / 4994, all AFFECTED=ALL; run_all
# ~181s + 180s idle == the reported 361s kill).
#
# This is the SYSTEMIC fix for a class the per-source stderr-isolation patches
# (tasks 4802/4887/4931) could not close — those caught bare nested-subprocess
# leaks but never the assertion-text quotes (the test's own legitimate stdout).
# Rewriting the shared `@@REIFY_CLOCK_` prefix to `@@REIFY_QUOTED_CLOCK_` keeps the
# text human-readable while breaking BOTH substring and line-anchored matching.
# (Layer 2, dark_factory:1916, additionally anchors _match_clock_marker to
# line-start so quoted-in-prose tokens never match from any project — belt-and-
# braces; either layer alone closes the hole.)
#
# Scope: every member's captured or streamed output, on every branch (pool
# replay, member subset, --scope host-infra, legacy), plus the Summary
# FAILED-DETAIL region -- all through the one $_RA_SANITIZE_SED chain below.
_RA_CLOCK_SANITIZE='s/@@REIFY_CLOCK_/@@REIFY_QUOTED_CLOCK_/g'

# Rule 2 (task #6389) -- the SLOT-TIMEOUT sentinel family, a SEPARATE variable
# rather than a widening of the clock rule above.
#
# Different consumer, different failure: this one is read by dark-factory's
# verify FAILURE CLASSIFIER (orchestrator/src/orchestrator/verify_classify.py,
# `_SLOT_TIMEOUT_SENTINEL_RE`, consumed by classify_failure), not by the
# clock-stop timeout parser. A live `@@REIFY_SLOT_TIMEOUT@@` anywhere in the
# aggregated verify-leg output makes DF classify the ENTIRE leg as
# SEMAPHORE_TIMEOUT -- an infra hold, not a branch fault -- so the merge gate
# blocks on a phantom starvation instead of reporting the real test failure.
# run_all is a TEST RUNNER: a sentinel that arrived inside a MEMBER's captured
# output is that member quoting or fixture-emitting the token, never a real
# starved acquire by run_all itself, so neutralizing it here loses no signal.
#
# Same two pollution shapes as the clock family, and the same reason the
# per-source stderr-diversion patches (tasks 6255/6278/6291/6353) cannot close
# the class on their own: they keep an AUDITED member's own capture clean, but
# a new or unaudited member that quotes the token in assertion prose walks
# straight past them. Prefix rewrite keeps the text human-readable while
# breaking DF's `^[ \t]*` line-anchored matcher.
#
# SEAM CARVE-OUT -- deliberately NOT covered, and it must stay that way:
# run_all's OWN pool-wait sentinel. It rides the pool worker subshell's
# INHERITED parent fd 2 (see the note at the _H2_POOL_TIMEOUT_REASON site
# below); _ra_run_member's capture redirect is scoped to the member spawn
# only, so that sentinel never enters this re-emission path at all.
# It must keep reaching DF verbatim: run_all's pool wait is the one
# finite-WAIT path absent from DF's three-basename allowlist, which makes the
# sentinel its ONLY classification route. Pinned behaviourally by
# tests/infra/test_slot_timeout_marker.sh Section C (C1/C2/C5).
#
# Scope: identical to the clock rule -- every member's output on every
# branch. That includes the `REIFY_RUN_ALL_MEMBER_SUBSET` run, which IS
# dark-factory's OWN retry and so runs ON the DF-parsed stream: the path that
# most NEEDS this rule.
_RA_SLOT_SANITIZE='s/@@REIFY_SLOT_/@@REIFY_QUOTED_SLOT_/g'

# Rule 3 (task #6389) -- dark-factory's OTHER slot anchor: the per-wrapper
# `<basename>.sh: failed to acquire <what> within <N>s` deadline lines
# (verify_classify.py `_SLOT_ACQUIRE_DEADLINE_RE`, three-basename allowlist:
# lib_test_semaphore | cargo-test-occt-gated | lib_lane_x_flock).
#
# WHY A THIRD RULE AND NOT A WIDER RULE 2: these lines carry no `@@` token at
# all, so a prefix rewrite is STRUCTURALLY INAPPLICABLE to them. They are a
# second, independent route to the same SEMAPHORE_TIMEOUT verdict, and closing
# only the sentinel half would leave the classification fully reachable.
#
# The three-name allowlist is DF's, transcribed here, so two sets must agree.
# That it still equals reify's ACTUAL set of deadline-line emitters is
# MACHINE-CHECKED (test_slot_timeout_marker.sh A6f/A6g derive both sides -- the
# allowlist back out of this very expression, the emitters out of scripts/*.sh
# -- so a fourth reify wrapper landing without a widened alternation turns RED
# rather than silently escaping the rule). The DF half -- that DF's own
# allowlist has not grown past these three -- is cross-repo and stays a
# documented manual re-verification against verify_classify.py.
#
# MEASURED GROUNDING (esc-5623): the archived verify log that DF mislabelled as
# a semaphore starvation contained ZERO anchored sentinels and exactly THREE of
# these basename lines -- quoted by infra tests, not emitted by a real starved
# acquire. Removing precisely those three lines flipped `classify_failure` from
# `semaphore_timeout` to `test_failure`. The basename half was the whole cause.
#
# WHY `[quoted]` AND NOT AN INDENT: DF's matcher tolerates LEADING HORIZONTAL
# WHITESPACE ONLY (`^[ \t]*`), so shifting the line right neutralizes nothing.
# VERIFIED against the live regex, not assumed -- an indent still matches all
# four grounded shapes (bare, indented, `ERROR: `-prefixed, and the
# `within unlimiteds` wart) -- and pinned by test_slot_timeout_marker.sh H2c so
# a future "just indent it" simplification turns RED. Inserting `[quoted]`
# breaks the required `\.sh: failed to acquire` literal while keeping the
# basename, the message, `LOCK=` and `N=` intact, so the diagnostic stays
# readable and greppable for a human. Unanchored/global for the same reason the
# clock rule is: the real HG-2 shape is a multi-line capture whose continuation
# can land at any column.
#
# ACCEPTED TRADE-OFF: a GENUINE starved acquire inside a MEMBER now loses
# both anchors from the re-emitted stream. That is the deliberate cost of a
# systemic layer, and two things carry the load instead -- run_all's own fd-2
# pool sentinel (below, never sanitized) stays the classifiable signal for the
# runner's own starvation, and DF's failing-leg scoping means a member that
# actually aborts on rc=75 still fails loudly with its own FAIL detail.
#
# Scope: the same as rules 1 and 2 -- every member's output on every branch.
# run_all's OWN H9 Lane-X acquire failure line uses basename `run_all.sh`,
# which is outside DF's three-name allowlist, and is deliberately untouched.
_RA_SLOT_BASENAME_SANITIZE='s/\(lib_test_semaphore\|cargo-test-occt-gated\|lib_lane_x_flock\)\.sh: failed to acquire /\1.sh[quoted]: failed to acquire /g'

# THE APPLIED CHAIN, hoisted to exactly one definition (task #6389).
#
# Three application sites below sanitize, and they MUST sanitize identically:
# _ra_emit_sanitized feeds the deferred per-member replay, _ra_sanitize_stream
# the live member stream, and _ra_collect_fail_detail the Summary FAILED
# region that verify.sh / dark-factory's merge-gate block reason quote
# verbatim. Written out as independent `sed -e ... -e ... -e ...` chains they
# would agree only by inspection -- a fourth rule wired into one site and
# forgotten at another would leave that one quietly unsanitized, and nothing
# would notice. One shared array makes that drift STRUCTURALLY impossible
# rather than merely tested-for. tests/infra/test_slot_timeout_marker.sh A6
# resolves the replay's and the collector's chains through THIS definition
# (A6a) and asserts their derived, ordered rule lists are identical (A6e); the
# live stream is held to every rule on real run_all output by
# test_run_all.sh T33f/T33g.
#
# Still separate `-e` expressions rather than one combined script: each rule
# stays independently readable, independently commented, and independently
# extractable BY NAME, which is what lets A6 report exactly which rules run.
_RA_SANITIZE_SED=(-e "$_RA_CLOCK_SANITIZE" -e "$_RA_SLOT_SANITIZE" -e "$_RA_SLOT_BASENAME_SANITIZE")

# _ra_note_slot_rewrite <captured-output-file> [member-name]
#   Debuggability breadcrumb for $_RA_SLOT_BASENAME_SANITIZE (task #6389).
#
#   The sentinel rewrite announces itself -- `@@REIFY_QUOTED_SLOT_TIMEOUT@@`
#   is visibly not the live token. The BASENAME rewrite deliberately does not:
#   `lib_test_semaphore.sh[quoted]: failed to acquire ...` reads the same
#   whether it came from a member quoting the line in assertion prose or from
#   a member that hit a REAL rc=75 deadline and continued. run_all's own fd-2
#   pool sentinel covers the runner's own starvation and DF's failing-leg
#   scoping covers the abort-loudly case, but neither leaves a breadcrumb for
#   that middle case -- so leave one here: one line, on run_all's OWN fd 2,
#   naming the member and the count, so a human grepping a slow merge-verify
#   log can tell a neutralized line from an untouched one.
#
#   Deliberately NOT anchored and deliberately not on stdout: it carries no
#   `@@` token and no `<basename>.sh: failed to acquire ` literal, so it
#   matches neither of DF's two slot patterns (pinned by H4b), and routing it
#   to stderr keeps it out of the stdout block structure that run_all's own
#   header/RESULT contracts are parsed from. Fail-open like every other
#   diagnostic on this path (INV-4): an unreadable file or a failed write is a
#   silent no-op and never changes an exit code.
_ra_note_slot_rewrite() {
    local _n
    _n="$(grep -acE -- '(lib_test_semaphore|cargo-test-occt-gated|lib_lane_x_flock)\.sh: failed to acquire ' "$1" 2>/dev/null || true)"
    [ "${_n:-0}" -gt 0 ] 2>/dev/null || return 0
    echo "INFO: run_all.sh neutralized ${_n} captured slot-deadline line(s) from ${2:-$(basename "$1")} (see _RA_SLOT_BASENAME_SANITIZE)" >&2 || return 0
}

# _ra_emit_sanitized <captured-output-file> [member-name]
#   cat a captured per-test output file to stdout with the marker families
#   above neutralized, via the single shared $_RA_SANITIZE_SED chain. A
#   missing file is a silent no-op, preserving the prior
#   `cat "$f" 2>/dev/null || true` re-emit semantics exactly. The optional
#   member name is diagnostics-only -- it labels the fd-2 breadcrumb above
#   and never affects what is emitted to stdout.
_ra_emit_sanitized() {
    [ -f "$1" ] || return 0
    _ra_note_slot_rewrite "$1" "${2:-}"
    sed "${_RA_SANITIZE_SED[@]}" "$1" 2>/dev/null || true
}

# ---------------------------------------------------------------------------
# _ra_collect_fail_detail <captured-file>  (task #5329, esc-5056-11 /
# esc-5053-13)
#
# Prints a failed member's structured/assertion FAIL lines, extracted from its
# captured output file, for the Summary block's FAILED region to re-emit
# (_ra_run_member stores them in the out file's fail-detail sidecar), letting
# verify.sh/dark-factory's merge-gate block reason name the offending
# file/reason verbatim instead of falling back to commit-overlap heuristics.
#
# Matches two line-anchored shapes:
#   branch 1: test_helpers.sh assert() failure lines, `  FAIL: <desc>`
#   branch 2: machine-parseable structured verdicts, `<TOKEN> FAIL <fields>`,
#             e.g. `HARNESS_KLOC_CAP FAIL crate=... reason=...`
# Branch 2 is anchored at the absolute start of the line (no leading
# whitespace permitted), so it never matches this script's own indented
# "  RESULT: FAIL (name)" lines.
#
# Sanitized with the SAME rule chain as _ra_emit_sanitized, and for a sharper
# reason: this region is what verify.sh and dark-factory's merge-gate block
# reason quote VERBATIM, so a marker token surviving here is quoted straight
# into a block reason. It applies the SAME $_RA_SANITIZE_SED array as
# _ra_emit_sanitized and _ra_sanitize_stream -- one definition, shared by every
# application site -- so they cannot drift by construction rather than by
# inspection; that this collector and _ra_emit_sanitized share it is pinned by
# test_slot_timeout_marker.sh A6e, and the resulting
# behaviour by H3 (slot family) and test_run_all.sh's T30e (clock family). The
# collector's own grep anchors are a SEPARATE contract from the sanitizer and
# are deliberately untouched.
#
# Fail-open: a missing/unreadable captured file, or zero matches, is a
# silent no-op -- this is pure observability layered on the failure path and
# must never itself become a new failure source or change any exit code
# (INV-4). Prints EVERY match: the _RA_FAIL_DETAIL_MAX bound is applied once,
# by _ra_record_result, which projects the same kept lines into both the text
# block (with its loud truncation-indicator line -- the repo's no-silent-caps
# convention) and the member_finish record (task 8685).
# ---------------------------------------------------------------------------
_ra_collect_fail_detail() {
    local _file="$1"
    [ -f "$_file" ] || return 0
    grep -aE '(^[[:space:]]*FAIL:|^[A-Za-z][A-Za-z0-9_]*[[:space:]]+FAIL([[:space:]]|$))' "$_file" 2>/dev/null \
        | sed "${_RA_SANITIZE_SED[@]}" || true
}

# _ra_emit_fail_detail <name>
#   Emits the collected FAIL-detail block for a failed member into the
#   Summary FAILED region, delimited so it structurally cannot collide with
#   any existing output-contract anchor (^--- Running: , ^=== Summary:,
#   ^=== FAILED:, ^FAILED ). No-op when nothing was collected for $name (no
#   bare/empty block for a signal-less failing test).
_ra_emit_fail_detail() {
    local _name="$1"
    [ -n "${_ra_fail_detail[$_name]:-}" ] || return 0
    echo "--- FAILED-DETAIL: $_name ---"
    printf '%s\n' "${_ra_fail_detail[$_name]}"
    echo "--- END FAILED-DETAIL: $_name ---"
}

# ---------------------------------------------------------------------------
# Member runner and result recorder (task #8681). Every branch frames each
# member as header -> body -> verdict:
#   _ra_emit_member_header           the `--- Running: <name> ---` header;
#   _ra_run_member ... stream        a live body, sanitized as it streams, or
#   _ra_run_member ... capture       a silent run that _ra_replay_member
#                                    re-emits later;
#   _ra_record_result                the one RESULT: PASS/FAIL verdict.
# A run's outcome crosses back from a pool worker subshell through files: the
# rc file and the out file's fail-detail and duration sidecars.
# ---------------------------------------------------------------------------

# _ra_spawn_member <name> -- the ONE member spawn line. Every member runs
# under its budget, in a process group of its own (member_budget_run; the
# REIFY_RUN_ALL_MEMBER_TIMEOUT knob), and gets a private TMPDIR, removed when
# the member exits (member_tmpdir_run), the git-env scrub, an unset
# REIFY_RUN_ALL_MEMBER_SUBSET (that knob filters this run's discovery only; a
# member that drives run_all.sh over its own fixtures must not inherit the
# filter), an unset REIFY_VERIFY_EVENT_LOG (no member writes the parent
# channel, PRD §4 C4), FD 9 closed (no member holds a lock FD this run or its
# caller opened) and the run's saved stdout/stderr closed (so no member, nor a
# background child it leaves behind, holds the verify stream open). The body
# is a subshell so those closes never reach the main shell, where a deferred
# TERM trap runs inside this call and writes through the saved fds.
# The scrub is the printed `env -u ...` argv, not the reify_git_env_scrub
# function, because timeout must exec the command and cannot exec a function.
_ra_spawn_member() (
    exec 9<&- {_RA_RUN_STDOUT_FD}>&- {_RA_RUN_STDERR_FD}>&-
    # shellcheck disable=SC2046  # the scrub prefix is deliberately split into argv words
    member_tmpdir_run "${TMPDIR:-/tmp}" member_budget_run "$_RA_MEMBER_TIMEOUT" "$_RA_MEMBER_KILL_GRACE" \
        $(reify_git_env_scrub_prefix) -u REIFY_RUN_ALL_MEMBER_SUBSET -u REIFY_VERIFY_EVENT_LOG bash "$INFRA_DIR/$1"
)

# _ra_sanitize_stream -- stdin to stdout through the one $_RA_SANITIZE_SED
# chain, line-buffered so a live member's output is never held back.
_ra_sanitize_stream() {
    sed -u "${_RA_SANITIZE_SED[@]}"
}

# _ra_write_rc <rc-file> <rc> -- atomic, so a reader sees no rc file or a
# whole one, never an empty one. `<rc-file>.tmp` matches no `*.rc` glob.
_ra_write_rc() {
    printf '%s\n' "$2" > "$1.tmp" && mv -f "$1.tmp" "$1"
}

# _ra_read_rc <rc-file> -- the recorded rc, or 1 when the file is missing or
# does not hold an integer: an unknown outcome is a failure.
_ra_read_rc() {
    local _rc
    _rc="$(cat "$1" 2>/dev/null)" || _rc=""
    if [[ "$_rc" =~ ^[0-9]+$ ]]; then
        printf '%s\n' "$_rc"
    else
        echo 1
    fi
}

# _ra_fail_detail_file <out-file> -- the path of an out file's fail-detail sidecar.
_ra_fail_detail_file() {
    printf '%s\n' "$1.detail"
}

# _ra_times_file <out-file> -- the path of an out file's times sidecar: the
# run's queued, started and ended event-clock instants (epoch ns, `-` when
# unknown). Never ends in .rc, so no `*.rc` glob sees it.
_ra_times_file() {
    printf '%s\n' "$1.times"
}

# _ra_started_file <rc-file> -- the path of a run's start record: the member's name,
# written before the spawn. The run is in flight while this exists and the rc
# file does not. Never ends in .rc, so no `*.rc` glob sees it.
_ra_started_file() {
    printf '%s\n' "$1.started"
}

# _ra_read_times <out-file> <queued-var> <started-var> <ended-var> -- loads the
# times sidecar's three instants; a `-`, a missing token or a missing sidecar
# loads empty (the record encodes that as null).
_ra_read_times() {
    local _rrt_q="" _rrt_s="" _rrt_e=""
    { read -r _rrt_q _rrt_s _rrt_e < "$(_ra_times_file "$1")"; } 2>/dev/null || true
    [ "$_rrt_q" != - ] || _rrt_q=""
    [ "$_rrt_s" != - ] || _rrt_s=""
    [ "$_rrt_e" != - ] || _rrt_e=""
    printf -v "$2" '%s' "$_rrt_q"
    printf -v "$3" '%s' "$_rrt_s"
    printf -v "$4" '%s' "$_rrt_e"
}

# _ra_duration_ms <out-var> <started-ns> <ended-ns> -- the one duration
# derivation: whole ms between two instants, else empty.
_ra_duration_ms() {
    local _rdm_ms=""
    if [[ "$2" =~ ^[0-9]+$ ]] && [[ "$3" =~ ^[0-9]+$ ]]; then
        _rdm_ms=$(( ($3 - $2) / 1000000 ))
    fi
    printf -v "$1" '%s' "$_rdm_ms"
}

# _ra_phase_tag <phase> -- the `phase <id> (<name>)` tag of the phase log
# (header, "Phase log"): the one home of its 1/2/2.5/3 numbering.
_ra_phase_tag() {
    case "$1" in
        pool) echo "phase 1 (pool)" ;;
        serial) echo "phase 2 (serial)" ;;
        retry) echo "phase 2.5 (retry)" ;;
        report) echo "phase 3 (report)" ;;
        *) echo "ERROR: run_all.sh: _ra_phase_tag: unknown phase '$1'" >&2; return 1 ;;
    esac
}

# _ra_phase_log <phase> <kind> <field>... -- prints one stderr line of the
# phase log: the one home of its `INFO: run_all.sh <tag> <kind>: <fields>` shape.
_ra_phase_log() {
    local _rpl_tag
    _rpl_tag="$(_ra_phase_tag "$1")"
    shift
    local _rpl_kind="$1"
    shift
    echo "INFO: run_all.sh $_rpl_tag $_rpl_kind: $*" >&2
}

# _ra_phase_begin <phase> <members> -- opens a phase and prints its start
# line. The open phase lives in run-lifetime globals because the TERM trap
# reads them; only this and _ra_phase_end_text write them. _RA_PHASE is set
# last: the trap reads the other two only once it is non-empty.
_ra_phase_begin() {
    _RA_PHASE_MEMBERS="$2"
    event_log_clock_ns _RA_PHASE_STARTED_NS
    _RA_PHASE="$1"
    _ra_phase_log "$1" start "members=$2"
}

# _ra_phase_elapsed_s <out-var> <ended-ns> -- the open phase's whole seconds
# from its start to <ended-ns>, else `unknown`.
_ra_phase_elapsed_s() {
    local _rpes_ms _rpes_s=unknown
    _ra_duration_ms _rpes_ms "$_RA_PHASE_STARTED_NS" "$2"
    if [ -n "$_rpes_ms" ]; then
        _rpes_s=$(( _rpes_ms / 1000 ))
    fi
    printf -v "$1" '%s' "$_rpes_s"
}

# _ra_phase_end_text [<ended-ns-out-var>] -- closes the open phase with its
# end line ONLY (no event record), from one clock read, and hands that
# instant back through the out-var.
_ra_phase_end_text() {
    local _rpen_ended _rpen_s
    event_log_clock_ns _rpen_ended
    _ra_phase_elapsed_s _rpen_s "$_rpen_ended"
    _ra_phase_log "$_RA_PHASE" end "members=$_RA_PHASE_MEMBERS" "elapsed_s=$_rpen_s"
    _RA_PHASE=""
    if [ -n "${1:-}" ]; then
        printf -v "$1" '%s' "$_rpen_ended"
    fi
}

# _ra_phase_finish -- closes the open phase with its end line AND its one
# phase_finish event record, both from the same clock read. The event
# channel's phases are pool, serial and retry; any other phase closes with
# _ra_phase_end_text.
_ra_phase_finish() {
    local _rpf_phase="$_RA_PHASE" _rpf_started="$_RA_PHASE_STARTED_NS" _rpf_ended
    _ra_phase_end_text _rpf_ended
    event_log_emit_phase_finish "$_rpf_phase" "$_rpf_started" "$_rpf_ended"
}

# _ra_timeout_file <out-file> -- the path of an out file's budget sidecar,
# present only when that run hit its REIFY_RUN_ALL_MEMBER_TIMEOUT.
_ra_timeout_file() {
    printf '%s\n' "$1.timeout"
}

# _ra_note_timeout <name> <out-file> <capture|stream> <rc> <elapsed-ms>
#   Records a run that hit its budget. It writes the out file's budget sidecar
#   (Phase 2.5 reads it), and appends a `MEMBER_TIMEOUT FAIL ...` line to the
#   out file, which the fail-detail collector then carries into FAILED-DETAIL
#   and member_finish. When streaming, it also prints that line live, inside
#   the member's block. Then one ERROR line on stderr names the member.
_ra_note_timeout() {
    local _name="$1" _out_file="$2" _mode="$3" _rc="$4" _secs=$(( $5 / 1000 )) _line
    _line="MEMBER_TIMEOUT FAIL member=$_name budget_s=$_RA_MEMBER_TIMEOUT elapsed_s=$_secs rc=$_rc"
    : > "$(_ra_timeout_file "$_out_file")" || true
    printf '%s\n' "$_line" >> "$_out_file" || true
    if [ "$_mode" = stream ]; then
        printf '%s\n' "$_line"
    fi
    echo "ERROR: run_all.sh: member $_name exceeded its ${_RA_MEMBER_TIMEOUT}s budget (elapsed ${_secs}s, rc=$_rc); its process group was killed -- recorded as FAILED" >&2
}

# _ra_run_member <name> <out-file> <rc-file> <capture|stream> <attempt> [<queued-ns>]
#   capture: runs the member silently, both streams into <out-file>.
#   stream: runs it live, both streams merged and sanitized on the way to
#   stdout, tee'd RAW into <out-file> (the fail-detail collector and the slot
#   breadcrumb read raw bytes). It returns only once every process holding
#   the member's stdout has closed it, so a background child's late output
#   stays inside the member's block, at the cost of waiting for that child.
#   <attempt> (1, or 2 for the Phase-2.5 retry) goes on the member_start
#   record written before the spawn. <queued-ns> is when a pool worker began
#   waiting for its slot. A run that hit its budget is recorded by
#   _ra_note_timeout first. Then writes the fail-detail sidecar (rc != 0),
#   the times sidecar (queued, started, ended on the event clock) and, LAST,
#   the rc file, so a reader that sees the rc also sees every sidecar. Before
#   the spawn it writes the start record (_ra_started_file), which names the
#   run to _ra_inflight_names for as long as the rc file is absent.
#   Returns 0 whatever the member did; the verdict is the rc file's.
_ra_run_member() {
    if [ "$#" -lt 5 ] || [ "$#" -gt 6 ]; then
        echo "ERROR: run_all.sh: _ra_run_member: usage: <name> <out-file> <rc-file> <capture|stream> <attempt> [<queued-ns>] (got $# args)" >&2
        return 64
    fi
    local _name="$1" _out_file="$2" _rc_file="$3" _mode="$4" _attempt="$5" _queued="${6:-}" _rc=0 _ps=()
    local _t0 _t1 _ms
    event_log_emit_member_start "$_name" "$_attempt" "$_mode"
    printf '%s\n' "$_name" > "$(_ra_started_file "$_rc_file")" || true
    event_log_clock_ns _t0
    case "$_mode" in
        capture)
            _ra_spawn_member "$_name" > "$_out_file" 2>&1 || _rc=$?
            ;;
        stream)
            # The member's own status, never the pipeline's: under pipefail a
            # tee or sed failure would otherwise flip the verdict.
            _ra_spawn_member "$_name" 2>&1 | tee "$_out_file" 9<&- | _ra_sanitize_stream 9<&- \
                && _ps=("${PIPESTATUS[@]}") || _ps=("${PIPESTATUS[@]}")
            _rc="${_ps[0]}"
            _ra_note_slot_rewrite "$_out_file" "$_name"
            ;;
        *)
            echo "ERROR: run_all.sh: _ra_run_member: mode must be capture or stream (got '$_mode')" >&2
            return 64
            ;;
    esac
    event_log_clock_ns _t1
    _ra_duration_ms _ms "$_t0" "$_t1"
    if member_budget_exceeded "$_rc" "$_ms" "$_RA_MEMBER_TIMEOUT"; then
        _ra_note_timeout "$_name" "$_out_file" "$_mode" "$_rc" "$_ms"
    fi
    local _detail
    _detail="$(_ra_fail_detail_file "$_out_file")"
    if [ "$_rc" -ne 0 ]; then
        _ra_collect_fail_detail "$_out_file" > "$_detail" || true
    else
        rm -f "$_detail"
    fi
    printf '%s %s %s\n' "${_queued:--}" "${_t0:--}" "${_t1:--}" > "$(_ra_times_file "$_out_file")" || true
    _ra_write_rc "$_rc_file" "$_rc"
    return 0
}

# _ra_emit_member_header <name>
_ra_emit_member_header() {
    echo ""
    echo "--- Running: $1 ---"
}

# _ra_replay_member <name> <out-file> [--retried <attempt-1-out-file> <attempt-1-label>]
#   Re-emits a captured run, sanitized. A retried member archives BOTH
#   attempts under its one header, between `--- attempt N` delimiters that do
#   not match `^--- Running: `, so the one-header-per-member contract holds.
#   The attempt-1 label says where that attempt ran: 'concurrent pool', or
#   'serial' for an intra-run-serial member's Phase-2 run.
_ra_replay_member() {
    local _name="${1:-}" _out_file="${2:-}"
    if [ "$#" -eq 5 ] && [ "$3" = "--retried" ]; then
        case "$5" in
            'concurrent pool'|serial) ;;
            *)
                echo "ERROR: run_all.sh: _ra_replay_member: attempt-1 label must be 'concurrent pool' or 'serial' (got '$5')" >&2
                return 64
                ;;
        esac
        echo "--- attempt 1 ($5) ---"
        _ra_emit_sanitized "$4" "$_name"
        echo "--- attempt 2 (serial retry) ---"
    elif [ "$#" -ne 2 ]; then
        echo "ERROR: run_all.sh: _ra_replay_member: usage: <name> <out-file> [--retried <attempt-1-out-file> <attempt-1-label>] (got $# args)" >&2
        return 64
    fi
    _ra_emit_sanitized "$_out_file" "$_name"
}

# _ra_record_result <name> <rc> <out-file> [--retried]
#   Prints the member's verdict and records it: a PASS after a serial retry is
#   flaky, a FAIL counts and takes the out file's fail detail (if any) into the
#   Summary FAILED region. Writes the member's ONE member_finish record (the
#   attempt is 2 when --retried).
#   The fail detail keeps the LAST _RA_FAIL_DETAIL_MAX collected lines; the
#   text block prefixes them with the omitted-count indicator line and the
#   record carries the same lines plus that count, so both projections come
#   from one bound and no reader parses the indicator.
_ra_record_result() {
    local _name="${1:-}" _rc="${2:-}" _out_file="${3:-}" _retried="${4:-}"
    if [ "$#" -lt 3 ] || [ "$#" -gt 4 ] || { [ -n "$_retried" ] && [ "$_retried" != "--retried" ]; }; then
        echo "ERROR: run_all.sh: _ra_record_result: usage: <name> <rc> <out-file> [--retried] (got: $*)" >&2
        return 64
    fi
    if ! [[ "$_rc" =~ ^[0-9]+$ ]]; then
        echo "ERROR: run_all.sh: _ra_record_result: rc for $_name must be an integer (got '$_rc')" >&2
        return 64
    fi
    local _attempt=1 _queued _started _ended _duration_ms
    [ -z "$_retried" ] || _attempt=2
    _ra_read_times "$_out_file" _queued _started _ended
    _ra_duration_ms _duration_ms "$_started" "$_ended"
    if [ "$_rc" -eq 0 ]; then
        if [ -n "$_retried" ]; then
            echo "  RESULT: PASS ($_name) [flaky: passed on serial retry]"
            flaky_names+=("$_name")
            event_log_emit_member_finish "$_name" "$_attempt" "$_rc" FLAKY_PASS "$_duration_ms" \
                "$_queued" "$_started" "$_ended" 0
        else
            echo "  RESULT: PASS ($_name)"
            event_log_emit_member_finish "$_name" "$_attempt" "$_rc" PASS "$_duration_ms" \
                "$_queued" "$_started" "$_ended" 0
        fi
        return 0
    fi
    echo "  RESULT: FAIL ($_name)"
    failures=$((failures + 1))
    failed_names+=("$_name")
    local _detail _omitted _text
    local -a _lines=() _kept=()
    _detail="$(_ra_fail_detail_file "$_out_file")"
    if [ -f "$_detail" ]; then
        mapfile -t _lines < "$_detail" || _lines=()
    fi
    _omitted=$(( ${#_lines[@]} - _RA_FAIL_DETAIL_MAX ))
    [ "$_omitted" -gt 0 ] || _omitted=0
    _kept=("${_lines[@]:_omitted}")
    if [ "${#_kept[@]}" -gt 0 ]; then
        printf -v _text '%s\n' "${_kept[@]}"
        _text="${_text%$'\n'}"
        if [ "$_omitted" -gt 0 ]; then
            _text="... ($_omitted earlier FAIL line(s) omitted; see per-test output above) ..."$'\n'"$_text"
        fi
        _ra_fail_detail["$_name"]="$_text"
    fi
    event_log_emit_member_finish "$_name" "$_attempt" "$_rc" FAIL "$_duration_ms" \
        "$_queued" "$_started" "$_ended" "$_omitted" "${_kept[@]+"${_kept[@]}"}"
    return 0
}

# _ra_serial_workdir_create -- the serial branches' scratch dir for member
# out and rc files, keyed by member basename; _ra_on_exit removes it. Its
# prefix differs from the pool's `reify-run-all-pool.`, which callers glob.
_ra_serial_workdir_create() {
    _RA_SERIAL_WORKDIR="$(mktemp -d "${TMPDIR:-/tmp}/reify-run-all-serial.XXXXXX")"
}

# _ra_run_serial_member <workdir> <name>
#   The policy every non-pool branch runs a member under: a worktree-gone
#   check, the header, a live streamed run, the check again on rc 127 (bash's
#   not-found exit, the direct symptom of a vanished worktree), then the
#   verdict. The checks exit run_all, so this runs in the MAIN shell only.
_ra_run_serial_member() {
    local _wd="$1" _name="$2" _rc
    _ra_interrupt_if_worktree_gone
    _ra_emit_member_header "$_name"
    _ra_run_member "$_name" "$_wd/$_name.out" "$_wd/$_name.rc" stream 1
    _rc="$(_ra_read_rc "$_wd/$_name.rc")"
    if [ "$_rc" -eq 127 ]; then
        _ra_interrupt_if_worktree_gone
    fi
    _ra_record_result "$_name" "$_rc" "$_wd/$_name.out"
}

# _ra_record_subset_skip <name> -- the member-subset framing for a discovered
# member it was not asked to run: acknowledged, never invoked, never a failure.
# Its member_finish is the SKIP record: attempt 0, no rc, no duration, no times.
_ra_record_subset_skip() {
    echo ""
    echo "--- Skipped (member-subset): $1 ---"
    echo "  RESULT: SKIP ($1)"
    member_subset_skipped+=("$1")
    event_log_emit_member_finish "$1" 0 "" SKIP "" "" "" "" 0
}

# _ra_emit_run_finish <interrupted> <failures> [failed-name...] -- the
# run_finish record. discovered, flaky_names and member_subset_skipped are
# read as LIVE state, as _ra_on_term reads them: this also closes the run
# from the interrupted exits, where no caller holds them.
# The first exit path to get here closes the run and every later call is a
# no-op, so a TERM landing between a written run_finish and the exit adds no
# second one. The flag is set after the write, so no TERM can cost the run
# its only run_finish.
_ra_emit_run_finish() {
    [ "$_RA_RUN_FINISH_WRITTEN" = 0 ] || return 0
    local _interrupted="$1" _failures="$2"
    shift 2
    event_log_emit_run_finish "$discovered" "$_failures" "$_interrupted" \
        "$#" "$@" \
        "${#flaky_names[@]}" "${flaky_names[@]+"${flaky_names[@]}"}" \
        "${#member_subset_skipped[@]}" "${member_subset_skipped[@]+"${member_subset_skipped[@]}"}"
    _RA_RUN_FINISH_WRITTEN=1
}

# _ra_on_exit -- the one EXIT handler: stops the pool's progress printer,
# removes the pool and serial scratch workdirs, and releases the H9 Lane-X
# lock if this run holds it. Each branch's explicit stop/release stays the
# primary path; this is the backstop for an early or signal-driven exit.
# _ra_on_term calls it too, so it is idempotent: each action clears the state
# it acted on, and a second call does nothing. A SIGKILL bypasses every trap:
# the progress printer then stops on its own once run_all's main pid is gone,
# and the remaining residue is the orphaned-test-binary reaper's
# (docs/notes/orphaned-test-binary-reaper.md).
_ra_on_exit() {
    if [ -n "${_h2_progress_pid:-}" ]; then
        kill "$_h2_progress_pid" 2>/dev/null || true
        _h2_progress_pid=""
    fi
    if [ -n "${_H2_WORKDIR:-}" ]; then
        rm -rf "$_H2_WORKDIR" || true
        _H2_WORKDIR=""
    fi
    if [ -n "${_RA_SERIAL_WORKDIR:-}" ]; then
        rm -rf "$_RA_SERIAL_WORKDIR" || true
        _RA_SERIAL_WORKDIR=""
    fi
    if [ "${_RA_LANE_X_HELD:-0}" = "1" ]; then
        lane_x_flock_release || true
        _RA_LANE_X_HELD=0
    fi
    return 0
}

# ---------------------------------------------------------------------------
# _ra_discovery_diag <rc> <lineno> <bash_command>  (task #5123, esc-5080-9)
#
# ERR-trap handler scoped around the H2 pool partition/pool-workdir block
# below (discovery runs once, above the branch chain, outside this scope).
# Under fleet-wide host overload that block was observed to die
# IMMEDIATELY after the "INFO: run_all.sh pool: N=" line with ZERO
# diagnostic -- an unguarded command inside it returned nonzero under
# `set -euo pipefail` and the script just exited, so the operator had no way
# to tell which command failed or why. The pool branch installs
# `trap '_ra_discovery_diag "$?" "$LINENO" "$BASH_COMMAND"' ERR` right after
# the INFO line and clears it (`trap - ERR`) right after the workdir
# setup, so this fires on the first unguarded failure in exactly that span
# (never the PSI-gate definition or Phases 1-3).
#
# Runs fail-open under `set +e` -- gathering diagnostic context must never
# itself become a new failure source or mask the real root cause -- reads
# loadavg and PSI avg10 best-effort, prints an actionable `ERROR: run_all.sh
# pool: ...` diagnostic to stderr, then RE-RAISES the exact captured exit
# code. Purely additive observability: no classifier/aggregation/exit-code
# behavior changes on either the failure or success path.
# ---------------------------------------------------------------------------
_ra_discovery_diag() {
    set +e
    local _rc="$1" _lineno="$2" _cmd="$3"
    local _la _avg10 _psi_proc

    _la="$( (cut -d' ' -f1-3 /proc/loadavg) 2>/dev/null )"
    [ -n "$_la" ] || _la="?"

    _psi_proc="${REIFY_RUN_ALL_POOL_PSI_PROC_PATH:-/proc/pressure/cpu}"
    if command -v cpu_admit_read_avg10 >/dev/null 2>&1; then
        _avg10="$(cpu_admit_read_avg10 "$_psi_proc" 2>/dev/null)"
    else
        _avg10=""
    fi
    [ -n "$_avg10" ] || _avg10="n/a"

    echo "ERROR: run_all.sh pool: discovery/partition stage failed (exit ${_rc}) at line ${_lineno}: command: ${_cmd}" >&2
    echo "ERROR: run_all.sh pool: host state at failure: loadavg=${_la} psi_cpu_avg10=${_avg10} (task #5123 discovery/partition guard)" >&2

    exit "$_rc"
}

# ---------------------------------------------------------------------------
# _ra_flaky_ledger_append <ledger> <infra-dir> <role> <run-id> <name>
# (task #5142)
#
# Persists one JSONL line to the durable FLAKY ledger <ledger> recording that
# <name> passed on the Phase-2.5 serial retry in run <run-id>, with the
# inbound verify <role> and the branch checked out at <infra-dir> --
# otherwise the only trace of a "flaky" reclassification is the transient
# `=== FLAKY ...` stdout line, which nothing archives or counts across runs.
#
# Pure observability, strictly additive (INV-4): fails OPEN (silent no-op)
# when REIFY_RUN_ALL_FLAKY_LEDGER_DISABLE=1, jq or flock is missing, or the
# ledger path/parent is unwritable -- a pure-observability subsystem must
# never break the suite. Crash-safe append via the repo's subshell-flock
# idiom (mirrors scripts/lib_slot_acquire.sh / lib_lane_x_flock.sh) into a
# dedicated `.lock` sibling file, so lock acquisition never contends with a
# reader opening the ledger itself.
# ---------------------------------------------------------------------------
_ra_flaky_ledger_append() {
    local _ledger="$1" _infra_dir="$2" _role="$3" _run_id="$4" _name="$5"
    [ "${REIFY_RUN_ALL_FLAKY_LEDGER_DISABLE:-}" = "1" ] && return 0
    command -v jq >/dev/null 2>&1 || return 0
    command -v flock >/dev/null 2>&1 || return 0

    local _branch _task _line
    _branch="$(reify_git_env_scrub git -C "$_infra_dir" rev-parse --abbrev-ref HEAD 2>/dev/null || true)"
    [ -n "$_branch" ] || _branch="unknown"
    case "$_branch" in
        task/*) _task="${_branch#task/}" ;;
        *) _task="unknown" ;;
    esac

    _line="$(jq -cn \
        --arg ts "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
        --arg test "$_name" \
        --arg role "$_role" \
        --arg task "$_task" \
        --arg branch "$_branch" \
        --arg run_id "$_run_id" \
        '{ts:$ts,test:$test,role:$role,task:$task,branch:$branch,run_id:$run_id}' 2>/dev/null || true)"
    [ -n "$_line" ] || return 0

    mkdir -p "$(dirname "$_ledger")" 2>/dev/null || true
    ( flock 9 || exit 0; printf '%s\n' "$_line" >> "$_ledger" ) 9>>"${_ledger}.lock" 2>/dev/null || true
    return 0
}

# ---------------------------------------------------------------------------
# _ra_flaky_chronic_check <ledger> <n> <m> <name>  (task #5142)
#
# Scans the durable FLAKY ledger <ledger> and, when <name> appears in >=<n>
# of the last <m> DISTINCT recorded run_ids, emits a loud `WARNING: chronic flaky member ...` line to STDERR. "Last M
# runs" = the last M distinct run_ids present in the ledger file, which is
# append-only in chronological order -- a run with zero flaky members writes
# no ledger line by design, so M is necessarily measured over recorded/
# flaky runs only (see design_decisions in the task plan).
#
# Pure observability, strictly additive (INV-4): this NEVER touches the
# exit code or any stdout line -- hard-failing on repeat offenders is a
# policy explicitly deferred to Leo (2026-07-08 flakiness survey; task
# #5142). Fails OPEN (silent no-op) when REIFY_RUN_ALL_FLAKY_LEDGER_DISABLE=1,
# jq is missing, or the ledger file is absent/empty -- a pure-observability
# subsystem must never break the suite.
# ---------------------------------------------------------------------------
_ra_flaky_chronic_check() {
    local _ledger="$1" _n="$2" _m="$3" _name="$4"
    [ "${REIFY_RUN_ALL_FLAKY_LEDGER_DISABLE:-}" = "1" ] && return 0
    command -v jq >/dev/null 2>&1 || return 0
    [ -s "$_ledger" ] || return 0

    local _count
    _count="$(jq -r '[.run_id,.test]|@tsv' "$_ledger" 2>/dev/null | awk -F'\t' -v name="$_name" -v m="$_m" '
        {
            if (!($1 in seen)) {
                order[++n] = $1
                seen[$1] = 1
            }
            if ($2 == name) {
                hit[$1] = 1
            }
        }
        END {
            start = n - m + 1
            if (start < 1) start = 1
            count = 0
            for (i = start; i <= n; i++) {
                if (hit[order[i]] == 1) count++
            }
            print count
        }
    ' 2>/dev/null || true)"
    case "$_count" in
        ''|*[!0-9]*) return 0 ;;
    esac
    [ "$_count" -ge "$_n" ] || return 0

    echo "WARNING: chronic flaky member $_name (flaky in $_count of last $_m recorded runs; N=$_n) -- run_all.sh serial retry-once is masking it; observability only, not hard-failing (policy deferred, task #5142)" >&2
    return 0
}

# ---------------------------------------------------------------------------
# _ra_partial_failed_names  (task #5147)
#
# Best-effort scan of the H2 pool workdir's per-member `.rc` bookkeeping
# (see the `.rc` writes in the pool/serial/retry phases below) for members
# that have already recorded a nonzero exit code -- used by _ra_on_term to
# attribute a partial FAILED marker when the outer timeout SIGTERMs mid-run,
# long before the normal Phase 3 emit block would otherwise run. Prints one
# name per line; prints nothing (silently) on the legacy/host-infra paths,
# which never set _H2_WORKDIR.
#
# Fail-open: this runs from inside a signal handler, so an error here must
# never prevent _ra_on_term from emitting its classifier marker -- every
# dereference below is guarded so a missing/empty _H2_WORKDIR, an unreadable
# `.rc` file, or an out-of-range index just yields whatever was gathered so
# far, never an error under set -u/set -e.
# ---------------------------------------------------------------------------
_ra_partial_failed_names() {
    [ -n "${_H2_WORKDIR:-}" ] && [ -d "${_H2_WORKDIR:-}" ] || return 0
    local _f _base _idx _rc _name
    for _f in "$_H2_WORKDIR"/*.rc; do
        [ -f "$_f" ] || continue
        # Exclude serial-retry .rc files -- mirrors the Phase-1 progress
        # printer's `! -name '*.retry.rc'` exclusion above: a retry .rc
        # shares its base member's index and is reconciled separately by
        # Phase 2.5/3, not part of the first-attempt bookkeeping this scan
        # reads.
        case "$_f" in
            *.retry.rc) continue ;;
        esac
        _base="$(basename "$_f" .rc)"
        [[ "$_base" =~ ^[0-9]+$ ]] || continue
        _idx="$_base"
        _rc="$(cat "$_f" 2>/dev/null || echo 0)"
        [[ "$_rc" =~ ^[0-9]+$ ]] || _rc=0
        [ "$_rc" -eq 0 ] && continue
        _name="${_h2_discovered_list[$((_idx-1))]:-}"
        [ -n "$_name" ] && printf '%s\n' "$_name"
    done
    return 0
}

# ---------------------------------------------------------------------------
# _ra_inflight_names  (task 9414)
#
# Prints, one per line, the name of every run that has started but has no rc
# file yet: the start record (_ra_started_file) exists and its rc file does
# not. _ra_on_term uses it to name the member a TERM cut short, which the
# `.rc` scan above cannot see because a running member has no rc file. It
# reads both live workdirs, the pool branch's (_H2_WORKDIR) and the serial
# branches' (_RA_SERIAL_WORKDIR: legacy, subset, host-infra). The record
# carries the name, so the index-keyed pool files and the name-keyed serial
# files are read alike. A pool worker still queued for its slot has written
# no start record, so it is not named.
#
# Fail-open for the same reason as _ra_partial_failed_names: it runs from
# inside the TERM handler, so a missing workdir or an unreadable record just
# yields whatever was gathered so far, and it always returns 0.
# ---------------------------------------------------------------------------
_ra_inflight_names() {
    local _wd _f _name
    for _wd in "${_H2_WORKDIR:-}" "${_RA_SERIAL_WORKDIR:-}"; do
        [ -n "$_wd" ] && [ -d "$_wd" ] || continue
        for _f in "$_wd"/*.started; do
            [ -f "$_f" ] || continue
            [ -e "${_f%.started}" ] && continue
            _name=""
            IFS= read -r _name < "$_f" 2>/dev/null || true
            [ -n "$_name" ] && printf '%s\n' "$_name"
        done
    done
    return 0
}

# ---------------------------------------------------------------------------
# _ra_on_term  (task #5147)
#
# TERM-signal handler: installed immediately below (before ANY phase work),
# so it covers both the pool and legacy-serial paths alike. The merge-tier
# outer envelope (verify.sh's run_all.sh add_tool line) wraps run_all.sh in
# `timeout --kill-after=...` -- timeout sends SIGTERM first (SIGKILL only after the kill-after grace
# period), so this handler gets a real window to reclassify a mid-run kill
# BEFORE dark-factory's classifier falls through to a tree_sitter_generate_error
# mislabel for want of any Summary/FAILED line (the normal-path
# `=== Summary:` / `=== FAILED:` emit block at the end of this file never
# runs on a signal death).
#
# Emits, to the run's own STDOUT (the stream the normal-path marker uses and
# DF's `^FAILED\s` scan reads), saved at startup in _RA_RUN_STDOUT_FD because
# fd 1 may be a capture-mode member's out file when the trap fires:
#   - a distinct `=== Summary: INTERRUPTED ... ===` line, deliberately NOT
#     matching the byte-exact `=== Summary: N discovered, M failed ===`
#     substring the contract tests assert (T9a/T13b/T22e class).
#   - only while a phase is open, `=== INTERRUPTED in phase <id> (<name>):
#     members=<n> elapsed_s=<s> ===` (header, "Phase log"), naming the phase
#     the signal cut short.
#   - only while a member is still running, `=== IN-FLIGHT/HUNG: <names> ===`:
#     the members that started but have no rc file (_ra_inflight_names),
#     before the FAILED lines. It is printed only when there is one.
#   - `=== FAILED: <names> (partial) ===` (human-readable) and the bare
#     `FAILED <names> (partial)` classifier line (matches DF's `^FAILED\s`
#     reclassifier -- pattern #7b, checked before the tree-sitter mislabel).
# Then closes the event channel's run with an interrupted run_finish whose
# failed list is those same names (task 8685).
#
# Name attribution is best-effort and fail-open: the sorted-unique union of
# _ra_partial_failed_names (the .rc-file scan) and the existing failed_names
# array (covers the legacy path and any Phase-3 partial progress) -- the
# guaranteed deliverable is the classifier reclassification itself, so a
# gather error must never be able to suppress the marker. `set +e` covers
# the whole handler for exactly this reason.
#
# DELIBERATE even when the name union is empty (SIGTERM landed before any
# member recorded a nonzero exit -- e.g. all workers still in-flight): the
# bare `FAILED (partial)` classifier line is still emitted rather than a
# distinct not-yet-failed token, so an interrupted run with no confirmed
# member failure is still over-classified as a failure. A run that never
# reached a Summary line is abnormal regardless of attribution, and a
# distinct empty-names token (e.g. "INTERRUPTED (partial)") would only be
# safe once dark-factory's classifier is confirmed to recognize it -- a
# cross-repo change out of scope here (CLAUDE.md "Cross-repo seams": reify
# ships the primitive, dark-factory wires the invocation). Over-classifying
# a bare interrupt as a failure is the accepted tradeoff over risking a
# silent fall-through back to the tree_sitter_generate_error mislabel.
#
# Then runs the _ra_on_exit cleanup itself, after the `.rc` scan above has
# read the workdir it removes. The EXIT trap cannot be relied on for this:
# the re-raise below does not run it. Re-raises via `trap - TERM; kill -TERM
# $$` (rather than `exit`) so the process's recorded exit status reflects
# signal death (143).
# ---------------------------------------------------------------------------
_ra_on_term() {
    set +e
    local -a _names=() _inflight=()
    local _rot_now _rot_elapsed_s

    {
        echo ""
        echo "=== Summary: INTERRUPTED (outer timeout; partial results) ==="
        if [ -n "${_RA_PHASE:-}" ]; then
            event_log_clock_ns _rot_now
            _ra_phase_elapsed_s _rot_elapsed_s "$_rot_now"
            echo "=== INTERRUPTED in $(_ra_phase_tag "$_RA_PHASE"): members=$_RA_PHASE_MEMBERS elapsed_s=$_rot_elapsed_s ==="
        fi

        mapfile -t _inflight < <(_ra_inflight_names 2>/dev/null | sed '/^$/d' | sort -u)
        if [ "${#_inflight[@]}" -gt 0 ]; then
            echo "=== IN-FLIGHT/HUNG: ${_inflight[*]} ==="
        fi

        # One array feeds both the text lines and the run_finish record, so the
        # record's failed names equal the classifier line's by construction.
        mapfile -t _names < <(
            { _ra_partial_failed_names; printf '%s\n' "${failed_names[@]:-}"; } 2>/dev/null \
                | sed '/^$/d' | sort -u
        )

        # Unconditional even when $_names is empty -- see "DELIBERATE" above.
        echo "=== FAILED: ${_names[*]} (partial) ==="
        printf 'FAILED %s(partial)\n' "${_names[*]:+${_names[*]} }"

        # After the classifier lines, so the record can never pre-empt them.
        _ra_emit_run_finish true "${#_names[@]}" "${_names[@]+"${_names[@]}"}"
    } >&"$_RA_RUN_STDOUT_FD" 2>&"$_RA_RUN_STDERR_FD"

    _ra_on_exit >&"$_RA_RUN_STDOUT_FD" 2>&"$_RA_RUN_STDERR_FD"
    trap - TERM
    kill -TERM $$
}

# ---------------------------------------------------------------------------
# _ra_worktree_gone / _ra_interrupt_if_worktree_gone  (task #5261, W4e)
#
# _ra_worktree_gone: true (rc 0) only when the startup self-check was ARMED
# (_RA_SELFCHECK_ARMED=1) AND the sentinel is now missing -- see the "armed"
# gate comment above _RA_SELFCHECK_SENTINEL. Never true for any run that was
# not armed at startup (INV: strictly additive -- every existing fixture is
# unaffected).
#
# _ra_interrupt_if_worktree_gone: no-op unless _ra_worktree_gone; otherwise
# emits a line-anchored "=== INTERRUPTED (worktree removed) ===" marker to
# STDOUT (the same stream dark-factory's classifier reads), closes the event
# channel's run with an interrupted run_finish (task 8685) and exits
# _RA_INTERRUPTED_EXIT_CODE (99), bypassing the normal Summary/FAILED block
# entirely. _ra_on_exit still runs on this exit, cleaning up /tmp state and
# stopping the progress printer.
#
# MUST be called only from the MAIN shell (never inside a `( ) &` worker,
# where `exit` would only terminate the subshell, leaving the main shell
# none the wiser) -- see call sites below.
# ---------------------------------------------------------------------------
_ra_worktree_gone() {
    [ "$_RA_SELFCHECK_ARMED" = "1" ] || return 1
    [ -e "$_RA_SELFCHECK_SENTINEL" ] && return 1
    return 0
}

_ra_interrupt_if_worktree_gone() {
    _ra_worktree_gone || return 0
    echo ""
    echo "=== INTERRUPTED (worktree removed) ==="
    _ra_emit_run_finish true "$failures" "${failed_names[@]+"${failed_names[@]}"}"
    exit "${_RA_INTERRUPTED_EXIT_CODE:-99}"
}

failures=0
discovered=0
failed_names=()
declare -A _ra_fail_detail=()   # failed member name -> bounded FAIL-detail lines (task #5329)
flaky_names=()
member_subset_skipped=()
_RA_RUN_FINISH_WRITTEN=0
_RA_PHASE=""   # the open phase, set by _ra_phase_begin; "" between phases

# Install the TERM trap BEFORE any phase work (pool or legacy), so a
# mid-run outer-timeout SIGTERM is reclassified regardless of which path is
# active (task #5147). See _ra_on_term above. The EXIT cleanup is one handler
# for every branch; see _ra_on_exit.
# The run's own stdout/stderr are saved first: a TERM trap runs inside whatever
# redirect is active in the main shell when it fires (a capture-mode member's
# out file in Phase 2/2.5), so _ra_on_term writes through these fds, never
# through fd 1/2. They must exist before the trap does.
exec {_RA_RUN_STDOUT_FD}>&1 {_RA_RUN_STDERR_FD}>&2
trap _ra_on_term TERM
trap _ra_on_exit EXIT

echo "=== Running all infra tests in: $INFRA_DIR ==="

# ===========================================================================
# Content-addressed per-member SKIP engine (task 5273, merge-gate-riders PRD
# §4 rider γ). Drops a mapped drift-guard pool member from the merge-tier run
# when its declared tracked-file closure (run-all-skip-closures.manifest) is
# byte-identical (git tree compare + worktree-clean) to its last-executed-
# green main sha, so an unchanged member is not re-run every merge.
#
# Contract: _ra_skip_engine <infra-dir> <inbound-role> [member...] prints its
# decision lines and returns the kept members, in input order, in
# _RA_SKIP_KEPT. The verdict the post-run write needs stays in this section's
# own state below, read only by _ra_skip_state_write <failures>.
#
# PRODUCTION-INERT two-key + state-path gate: the engine does NOTHING (no
# decision lines, every member kept) unless ALL of
#   REIFY_RUN_ALL_CONTENT_SKIP=1
#   AND <inbound-role> == merge     (the caller passes _RA_INBOUND_ROLE, the
#                                    INBOUND role snapshot taken just before
#                                    `export DF_VERIFY_ROLE=task` above — NOT
#                                    the normalized DF_VERIFY_ROLE, which is
#                                    always "task" from that export onward)
#   AND REIFY_RUN_ALL_SKIP_STATE non-empty
# hold. So every existing run_all invocation / fixture (none set these) is a
# silent no-op, and activation is left to sibling task 5276 wiring the durable
# state path. Integrated in the POOL path only (the merge tier runs the pool);
# legacy/H9 paths and the background role never skip.
# ===========================================================================
_RA_SKIP_KEPT=()                 # result: the members the engine keeps, in input order
declare -A _RA_SKIP_DECL=()      # member basename -> declared closure paths (space-sep)
declare -A _RA_STATE_GREEN=()    # member -> last-executed-green main sha
declare -A _RA_STATE_AT=()       # member -> last_executed_at (epoch seconds)
declare -A _RA_STATE_MERGES=()   # member -> merges_at_last_exec
declare -A _RA_SKIP_SKIPPED=()   # member -> 1 iff skipped this run
declare -A _RA_SKIP_MAPPED=()    # member -> 1 iff it has a closure row (discovered this run)
_RA_STATE_NAMES=()               # every member name present in the state ledger
_RA_SKIP_EXEC_MAPPED=()          # members executed AND mapped this run (green advances in the post-run write)
_RA_SKIP_ACTIVE=0                # 1 iff the two-key + state-path gate is satisfied
_RA_SKIP_GLOBAL_MERGES=0         # global merge counter read from the ledger
_RA_SKIP_STATE_MISSING=0         # 1 iff the state path is set but the file is absent
_RA_SKIP_STATE_BAD=0             # 1 iff the state file contains a malformed line
_RA_SKIP_TOPLEVEL=""             # repo toplevel resolved from <infra-dir>
_RA_SKIP_INFRA_REL=""            # <infra-dir> path relative to toplevel (trailing slash, or "")
_RA_SKIP_SPECS=()                # scratch: closure pathspecs for one member

# _ra_skip_read_closures — populate _RA_SKIP_DECL from the closures manifest
# (RUN_ALL_SKIP_CLOSURES_MANIFEST override, default beside this script).
# Comment/blank lines stripped; graceful-degrade to empty (⇒ every member
# unmapped ⇒ full run) when the manifest is absent. Mirrors
# run-all-classification-lib.sh's manifest-reading convention.
_ra_skip_read_closures() {
    _RA_SKIP_DECL=()
    local _m="${RUN_ALL_SKIP_CLOSURES_MANIFEST:-$SCRIPT_DIR/run-all-skip-closures.manifest}"
    [ -f "$_m" ] || return 0
    local _key _rest
    while read -r _key _rest; do
        [ -n "$_key" ] || continue
        _RA_SKIP_DECL["$_key"]="$_rest"
    done < <(grep -v '^[[:space:]]*#' "$_m" | grep -v '^[[:space:]]*$')
    return 0
}

# _ra_skip_read_state — parse the REIFY_RUN_ALL_SKIP_STATE ledger into the
# _RA_STATE_* maps + the global merge counter. Line format (whitespace-
# delimited, no jq dependency on the read path):
#   __MERGES__ <int>                          the global merge counter
#   <member> <green_sha> <at_epoch> <merges>  one per mapped member
# Comment (^#) / blank lines ignored. Sets _RA_SKIP_STATE_MISSING when the
# path is set but the file is absent; sets _RA_SKIP_STATE_BAD on any
# non-conforming line (the storm-escape signal, acted on in the engine).
_ra_skip_read_state() {
    _RA_STATE_GREEN=(); _RA_STATE_AT=(); _RA_STATE_MERGES=()
    _RA_STATE_NAMES=()
    _RA_SKIP_GLOBAL_MERGES=0
    _RA_SKIP_STATE_MISSING=0
    _RA_SKIP_STATE_BAD=0
    local _s="${REIFY_RUN_ALL_SKIP_STATE:-}"
    if [ -z "$_s" ] || [ ! -f "$_s" ]; then
        _RA_SKIP_STATE_MISSING=1
        return 0
    fi
    local _f1 _f2 _f3 _f4 _extra
    while read -r _f1 _f2 _f3 _f4 _extra || [ -n "$_f1" ]; do
        [ -n "$_f1" ] || continue
        case "$_f1" in '#'*) continue ;; esac
        if [ "$_f1" = "__MERGES__" ]; then
            case "$_f2" in ''|*[!0-9]*) _RA_SKIP_STATE_BAD=1; continue ;; esac
            [ -z "$_f3" ] || { _RA_SKIP_STATE_BAD=1; continue; }
            _RA_SKIP_GLOBAL_MERGES="$_f2"
            continue
        fi
        # per-member: exactly 4 fields, fields 3 & 4 are epoch integers.
        if [ -z "$_f4" ] || [ -n "$_extra" ]; then _RA_SKIP_STATE_BAD=1; continue; fi
        case "$_f3" in ''|*[!0-9]*) _RA_SKIP_STATE_BAD=1; continue ;; esac
        case "$_f4" in ''|*[!0-9]*) _RA_SKIP_STATE_BAD=1; continue ;; esac
        _RA_STATE_GREEN["$_f1"]="$_f2"
        _RA_STATE_AT["$_f1"]="$_f3"
        _RA_STATE_MERGES["$_f1"]="$_f4"
        _RA_STATE_NAMES+=("$_f1")
    done < "$_s"
    return 0
}

# _ra_skip_closure_specs <member> — build _RA_SKIP_SPECS = declared closure
# paths ∪ the six IMPLICIT closure members, all repo-relative (via the
# <infra-dir>-relative prefix, so a hermetic fixture whose infra dir IS the
# toplevel and the real merge both resolve correctly). Own-file is implicit,
# so any change to the member's own source always invalidates its skip (K3).
_ra_skip_closure_specs() {
    local _name="$1" _rel="$_RA_SKIP_INFRA_REL" _p
    _RA_SKIP_SPECS=()
    for _p in ${_RA_SKIP_DECL[$_name]}; do
        _RA_SKIP_SPECS+=("$_p")
    done
    _RA_SKIP_SPECS+=(
        "${_rel}${_name}"
        "${_rel}test_helpers.sh"
        "${_rel}run_all.sh"
        "${_rel}run-all-classification-lib.sh"
        "${_rel}load_tolerance_lib.sh"
        "${_rel}run-all-classification.manifest"
        "${_rel}run-all-ambient-vars.manifest"
    )
}

# _ra_skip_engine <infra-dir> <inbound-role> [member...] — the driver. Called
# from the POOL path AFTER the H3 exclusion filter and BEFORE the pool/serial
# partition. Prints a per-member decision line and returns, in _RA_SKIP_KEPT,
# the members in input order minus each byte-identical mapped one it skips,
# so the caller's `discovered` counts only executed members (exactly like H3
# exclusion). Every path sets _RA_SKIP_KEPT; inert and storm-escape keep all.
_ra_skip_engine() {
    local _infra_dir="$1" _role="$2"
    shift 2
    _RA_SKIP_KEPT=("$@")
    _RA_SKIP_ACTIVE=0
    _RA_SKIP_SKIPPED=()
    _RA_SKIP_MAPPED=()
    _RA_SKIP_EXEC_MAPPED=()

    # Two-key + state-path inert gate. Any miss ⇒ silent no-op (feature off).
    [ "${REIFY_RUN_ALL_CONTENT_SKIP:-}" = "1" ] || return 0
    [ "$_role" = "merge" ] || return 0
    [ -n "${REIFY_RUN_ALL_SKIP_STATE:-}" ] || return 0
    _RA_SKIP_ACTIVE=1

    _RA_SKIP_TOPLEVEL="$(reify_git_env_scrub git -C "$_infra_dir" rev-parse --show-toplevel 2>/dev/null || true)"
    _RA_SKIP_INFRA_REL="$(reify_git_env_scrub git -C "$_infra_dir" rev-parse --show-prefix 2>/dev/null || true)"
    _ra_skip_read_closures
    _ra_skip_read_state

    # Storm-escape (fail-open, LOUD): the engine is ACTIVE (state path set) but
    # the state file is absent or contains a malformed line. Never guess or skip
    # on unknown state — emit exactly ONE loud line and run the FULL pool this
    # run (every member kept, no per-member decision lines). This is the
    # flaky-ledger amnesia lesson: degrade loudly, not silently. An unset/empty
    # state path is a DIFFERENT case (feature simply off) already handled by the
    # inert gate above, which returns before this point.
    if [ "$_RA_SKIP_STATE_MISSING" = "1" ] || [ "$_RA_SKIP_STATE_BAD" = "1" ]; then
        echo "WARNING: run_all.sh content-skip: state '${REIFY_RUN_ALL_SKIP_STATE:-}' absent or unparseable — running full pool (no skips this run)"
        return 0
    fi

    # Backstop thresholds (PRD §4.2(5)): fail-open to the default on a
    # malformed value (mirrors the _ra_chronic_n idiom). 0 is a legal value
    # (forces a backstop every run — used to tune/deactivate skipping).
    local _max_age _max_merges _now
    _max_age="${REIFY_RUN_ALL_SKIP_MAX_AGE_HOURS:-24}"
    case "$_max_age" in ''|*[!0-9]*) _max_age=24 ;; esac
    _max_merges="${REIFY_RUN_ALL_SKIP_MAX_MERGES:-25}"
    case "$_max_merges" in ''|*[!0-9]*) _max_merges=25 ;; esac
    _now="${EPOCHSECONDS:-$(date +%s)}"

    local _name _green _rc _wt _names _touch _at _merges_at _age _merges_since
    declare -A _skip_set=()
    local _skipped_any=0
    for _name in "$@"; do
        # Unmapped: no closure row ⇒ never skips (fail-open) ⇒ RUN (unmapped).
        if [ -z "${_RA_SKIP_DECL[$_name]+x}" ]; then
            echo "RUN (unmapped): $_name"
            continue
        fi
        _RA_SKIP_MAPPED["$_name"]=1
        # No green baseline ⇒ cannot prove content-clean ⇒ RUN (no-baseline).
        _green="${_RA_STATE_GREEN[$_name]:-}"
        if [ -z "$_green" ]; then
            echo "RUN (no-baseline): $_name"
            continue
        fi
        _ra_skip_closure_specs "$_name"
        # Committed delta over the closure (green..HEAD): non-zero rc (a diff,
        # or a git error such as a bad sha) ⇒ RUN (delta). Capture a
        # representative touched path (first changed file) for the log line.
        _rc=0
        reify_git_env_scrub git -C "$_RA_SKIP_TOPLEVEL" diff --quiet "$_green" HEAD -- "${_RA_SKIP_SPECS[@]}" 2>/dev/null || _rc=$?
        if [ "$_rc" -ne 0 ]; then
            _names="$(reify_git_env_scrub git -C "$_RA_SKIP_TOPLEVEL" diff --name-only "$_green" HEAD -- "${_RA_SKIP_SPECS[@]}" 2>/dev/null)" || _names=""
            _touch="${_names%%$'\n'*}"
            [ -n "$_touch" ] || _touch="(unknown)"
            echo "RUN (delta): $_name touched=$_touch"
            continue
        fi
        # Worktree delta over the closure (staged/unstaged/untracked) ⇒ RUN
        # (delta). The porcelain first line is `XY <path>`; strip the 3-char
        # status prefix to name the touched path.
        _wt="$(reify_git_env_scrub git -C "$_RA_SKIP_TOPLEVEL" status --porcelain -- "${_RA_SKIP_SPECS[@]}" 2>/dev/null || true)"
        if [ -n "$_wt" ]; then
            _touch="${_wt%%$'\n'*}"
            _touch="${_touch:3}"
            [ -n "$_touch" ] || _touch="(worktree)"
            echo "RUN (delta): $_name touched=$_touch"
            continue
        fi
        # Backstop: force a run at least once per MAX_AGE_HOURS / MAX_MERGES
        # even when content-clean (PRD §4.2(5)). Only checked on the
        # would-otherwise-SKIP path (delta/unmapped/no-baseline already run).
        _at="${_RA_STATE_AT[$_name]:-0}"
        _merges_at="${_RA_STATE_MERGES[$_name]:-0}"
        _age=$(( _now - _at ))
        _merges_since=$(( _RA_SKIP_GLOBAL_MERGES - _merges_at ))
        if [ "$_age" -ge $(( _max_age * 3600 )) ] || [ "$_merges_since" -ge "$_max_merges" ]; then
            echo "RUN (backstop-due): $_name"
            continue
        fi
        # Content-clean AND within the backstop window ⇒ SKIP.
        echo "SKIP (content-clean): $_name green=$_green"
        _skip_set["$_name"]=1
        _skipped_any=1
    done

    for _name in "${!_skip_set[@]}"; do _RA_SKIP_SKIPPED["$_name"]=1; done

    # Executed mapped members (mapped AND not skipped) — their green_sha
    # advances in the post-run ledger write (_ra_skip_state_write, step-12)
    # after an all-pass run. A skipped mapped member keeps its prior entry.
    for _name in "${!_RA_SKIP_MAPPED[@]}"; do
        [ "${_skip_set[$_name]:-0}" = "1" ] || _RA_SKIP_EXEC_MAPPED+=("$_name")
    done

    # The kept list without skipped members (H3-analogous).
    if [ "$_skipped_any" -eq 1 ]; then
        _RA_SKIP_KEPT=()
        for _name in "$@"; do
            [ "${_skip_set[$_name]:-0}" = "1" ] || _RA_SKIP_KEPT+=("$_name")
        done
    fi
    return 0
}

# _ra_skip_state_write <failures> — post-run ledger advance (task 5273,
# step-12). Called once from the exit path, and writes ONLY when the engine was
# ACTIVE and every executed member passed (<failures> is 0) — green shas
# advance only on all-pass.
# Executed mapped members (_RA_SKIP_EXEC_MAPPED) record green_sha=HEAD + a
# refreshed timestamp + merges_at_last_exec=the bumped global counter; every
# other prior ledger entry (skipped members, members not discovered this run)
# is preserved verbatim; the global counter bumps by one. Crash-safe rewrite:
# a temp file renamed into place under the flaky-ledger flock idiom (a `.lock`
# sibling). Fail-open — any error (unwritable path, missing flock/git) leaves
# the run's exit code untouched; this is an optimization side effect, never a
# gate. Under the storm-escape path _RA_SKIP_EXEC_MAPPED is empty, so a missing
# ledger self-heals to a valid empty ledger (skipping resumes on a later run).
_ra_skip_state_write() {
    [ "$_RA_SKIP_ACTIVE" = "1" ] || return 0
    [ "$1" -eq 0 ] || return 0
    command -v flock >/dev/null 2>&1 || return 0
    local _state="${REIFY_RUN_ALL_SKIP_STATE:-}"
    [ -n "$_state" ] || return 0

    local _head _now _new_global
    _head="$(reify_git_env_scrub git -C "$_RA_SKIP_TOPLEVEL" rev-parse HEAD 2>/dev/null || true)"
    [ -n "$_head" ] || return 0
    _now="${EPOCHSECONDS:-$(date +%s)}"
    _new_global=$(( _RA_SKIP_GLOBAL_MERGES + 1 ))

    # Compose the new ledger body: executed mapped members advanced to HEAD,
    # then every prior entry not already advanced preserved verbatim.
    declare -A _written=()
    local _m _body=""
    for _m in "${_RA_SKIP_EXEC_MAPPED[@]+${_RA_SKIP_EXEC_MAPPED[@]}}"; do
        [ "${_written[$_m]:-0}" = "1" ] && continue
        _written["$_m"]=1
        _body+="$_m $_head $_now $_new_global"$'\n'
    done
    for _m in "${_RA_STATE_NAMES[@]+${_RA_STATE_NAMES[@]}}"; do
        [ "${_written[$_m]:-0}" = "1" ] && continue
        _written["$_m"]=1
        _body+="$_m ${_RA_STATE_GREEN[$_m]} ${_RA_STATE_AT[$_m]} ${_RA_STATE_MERGES[$_m]}"$'\n'
    done

    mkdir -p "$(dirname "$_state")" 2>/dev/null || true
    local _tmp="${_state}.tmp.$$"
    (
        flock 9 || exit 0
        { printf '__MERGES__ %s\n' "$_new_global"; printf '%s' "$_body"; } > "$_tmp" \
            && mv -f "$_tmp" "$_state"
    ) 9>>"${_state}.lock" 2>/dev/null || true
    rm -f "$_tmp" 2>/dev/null || true
    return 0
}

# ---------------------------------------------------------------------------
# H2 concurrent-pool substrate detection. The pool activates only when every
# pool lib below is present AND flock is on PATH AND REIFY_RUN_ALL_POOL_DISABLE
# is not set; otherwise run_all.sh falls back to the legacy all-serial loop
# (same output contract). The classification lib is not optional pool
# substrate: it IS discovery, so it is hard-required on every path.
# ---------------------------------------------------------------------------
_H2_REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
_H2_CLASSIFICATION_LIB="$SCRIPT_DIR/run-all-classification-lib.sh"
[ -f "$_H2_CLASSIFICATION_LIB" ] || { echo "ERROR: run_all.sh: discovery requires the classification lib at $_H2_CLASSIFICATION_LIB" >&2; exit 1; }
# shellcheck source=tests/infra/run-all-classification-lib.sh
source "$_H2_CLASSIFICATION_LIB"
_H2_SPAWN_ORDER_LIB="$SCRIPT_DIR/run-all-spawn-order-lib.sh"
[ -f "$_H2_SPAWN_ORDER_LIB" ] || { echo "ERROR: run_all.sh: the pool's start order requires the spawn-order lib at $_H2_SPAWN_ORDER_LIB" >&2; exit 1; }
# shellcheck source=tests/infra/run-all-spawn-order-lib.sh
source "$_H2_SPAWN_ORDER_LIB"
_H2_SLOT_ACQUIRE_LIB="$_H2_REPO_ROOT/scripts/lib_slot_acquire.sh"
_H2_CPU_ADMIT_LIB="$_H2_REPO_ROOT/scripts/cpu-admit.sh"
_H2_LOAD_TOLERANCE_LIB="$SCRIPT_DIR/load_tolerance_lib.sh"

# FLAKY ledger path (task #5142): overridable for test isolation; defaults
# under the repo's git-ignored data/verify-logs/ tree (.git/info/exclude),
# so the default file is never accidentally committed.
_RA_FLAKY_LEDGER="${REIFY_RUN_ALL_FLAKY_LEDGER:-$_H2_REPO_ROOT/data/verify-logs/flaky-ledger.jsonl}"

# Chronic-offender scan thresholds (task #5142): resolved unconditionally
# (common to both the pool and legacy-serial paths, mirroring _RA_FLAKY_LEDGER
# above) since the Summary block that consumes them runs on every path. Pure
# observability / strictly additive (INV-4), mirroring the
# REIFY_RUN_ALL_PROGRESS_SECS idiom below: a malformed value fails OPEN to
# the default rather than exiting -- see _ra_flaky_chronic_check.
_ra_chronic_n="${REIFY_RUN_ALL_FLAKY_CHRONIC_N:-3}"
case "$_ra_chronic_n" in
    ''|*[!0-9]*) _ra_chronic_n=3 ;;
esac
[ "$_ra_chronic_n" -ge 1 ] || _ra_chronic_n=3

_ra_chronic_m="${REIFY_RUN_ALL_FLAKY_CHRONIC_M:-20}"
case "$_ra_chronic_m" in
    ''|*[!0-9]*) _ra_chronic_m=20 ;;
esac
[ "$_ra_chronic_m" -ge 1 ] || _ra_chronic_m=20

# Bound on how many extracted FAIL-detail lines _ra_collect_fail_detail keeps
# per failed member (task #5329). Pure observability / strictly additive
# (INV-4): a malformed value fails OPEN to 10 rather than exiting, mirroring
# _ra_chronic_n/_ra_chronic_m above.
_RA_FAIL_DETAIL_MAX="${REIFY_RUN_ALL_FAIL_DETAIL_MAX:-10}"
case "$_RA_FAIL_DETAIL_MAX" in
    ''|*[!0-9]*) _RA_FAIL_DETAIL_MAX=10 ;;
esac
[ "$_RA_FAIL_DETAIL_MAX" -ge 1 ] || _RA_FAIL_DETAIL_MAX=10

_H2_POOL_ACTIVE=1
if [ "${REIFY_RUN_ALL_POOL_DISABLE:-}" = "1" ]; then
    _H2_POOL_ACTIVE=0
fi
if [ "$_H2_POOL_ACTIVE" -eq 1 ]; then
    if [ ! -f "$_H2_SLOT_ACQUIRE_LIB" ] || \
       [ ! -f "$_H2_CPU_ADMIT_LIB" ] || [ ! -f "$_H2_LOAD_TOLERANCE_LIB" ] || \
       ! command -v flock >/dev/null 2>&1; then
        _H2_POOL_ACTIVE=0
    fi
fi

if [ "$_H2_POOL_ACTIVE" -eq 1 ]; then
    # shellcheck disable=SC1090
    source "$_H2_SLOT_ACQUIRE_LIB"
    # shellcheck disable=SC1090
    source "$_H2_CPU_ADMIT_LIB"
    # shellcheck disable=SC1090
    source "$_H2_LOAD_TOLERANCE_LIB"
fi

# ---------------------------------------------------------------------------
# Discovery, ONCE, before the branch chain. classification_discovered_set is
# the only discovery predicate; every branch below runs a filter over its
# output: the H3 default scope (pool + legacy), the H9 host-exclusive bucket,
# and the member subset (shared with the count-only probe).
# ---------------------------------------------------------------------------

# _ra_select_bucket <keep|drop> <bucket> [name...] -- print, in input order,
# the names that are (keep) or are not (drop) declared in <bucket>.
_ra_select_bucket() {
    local _mode="$1" _bucket="$2" _want _name
    shift 2
    case "$_mode" in
        keep) _want=1 ;;
        drop) _want=0 ;;
        *)
            echo "ERROR: run_all.sh: _ra_select_bucket mode must be keep or drop (got '$_mode')" >&2
            return 64
            ;;
    esac
    local -A _declared=()
    while IFS= read -r _name; do
        [ -n "$_name" ] || continue
        _declared["$_name"]=1
    done < <(classification_bucket "$_bucket")
    for _name in "$@"; do
        [ "${_declared[$_name]:-0}" = "$_want" ] || continue
        printf '%s\n' "$_name"
    done
}

# _ra_in_member_subset <name> -- is <name> named by REIFY_RUN_ALL_MEMBER_SUBSET?
_ra_in_member_subset() {
    [ "${_ra_member_subset[$1]:-0}" = "1" ]
}

_ra_discovered=()
while IFS= read -r _ra_name; do
    [ -n "$_ra_name" ] || continue
    _ra_discovered+=("$_ra_name")
done < <(classification_discovered_set "$INFRA_DIR")

# H3 flip-seam (task 4925): REIFY_RUN_ALL_EXCLUDE_HOST_INFRA set to EXACTLY
# "1" drops the host-exclusive bucket from the members the pool and legacy
# branches run. Unset/empty/"0"/garbage keep the FULL discovered set (DA1:
# strictly additive default; a malformed knob must never silently drop
# host-infra coverage).
_ra_default_scope_members=()
if [ "${REIFY_RUN_ALL_EXCLUDE_HOST_INFRA:-}" = "1" ]; then
    while IFS= read -r _ra_name; do
        _ra_default_scope_members+=("$_ra_name")
    done < <(_ra_select_bucket drop host-exclusive "${_ra_discovered[@]+"${_ra_discovered[@]}"}")
else
    _ra_default_scope_members=("${_ra_discovered[@]+"${_ra_discovered[@]}"}")
fi

# ---------------------------------------------------------------------------
# REIFY_RUN_ALL_MEMBER_SUBSET tokenization (task #5288): computed ONCE here,
# before the branch chain, like the discovery list above. Unquoted
# expansion is deliberate -- it word-splits the space-delimited knob value;
# empty tokens (leading/trailing/repeated whitespace) are skipped. An unset,
# empty, or whitespace-only value yields an EMPTY set, so the branch below
# (`elif [ "${#_ra_member_subset[@]}" -gt 0 ]`) never engages and the
# UNCHANGED pool/legacy path runs the full discovered set -- a malformed
# knob must never silently run zero tests (mirrors EXCLUDE_HOST_INFRA's
# additive-default/DA1 ethos).
# ---------------------------------------------------------------------------
declare -A _ra_member_subset=()
for _ra_subset_tok in ${REIFY_RUN_ALL_MEMBER_SUBSET:-}; do
    [ -n "$_ra_subset_tok" ] && _ra_member_subset["$_ra_subset_tok"]=1
done

# ---------------------------------------------------------------------------
# Count-only probe (task 5373): REIFY_RUN_ALL_SUBSET_COUNT_ONLY=1 is a
# hermetic, NO-EXECUTION probe consumed by verify.sh's honest retry marker
# (@@REIFY_RETRY_SCOPE=failed_only@@ ... run_all=<n>). verify.sh forks this at
# plan-BUILD time to learn how many named REIFY_RUN_ALL_MEMBER_SUBSET members
# run_all.sh would ACTUALLY run, so the marker reports the post-validation
# matched count instead of a raw word-count that a stale/renamed basename --
# the very case the member-subset branch below drops with a loud stderr
# WARNING (search "not found in $INFRA_DIR") -- would silently inflate.
# The probe and the member-subset branch share _ra_discovered and
# _ra_in_member_subset, so their counts agree by construction. It prints a
# single machine token and exits 0 BEFORE the branch chain runs any member,
# so the fork stays hermetic and keeps verify.sh's --print-plan oracle valid
# (count-only runs NO tests). Gated ONLY on the knob = exactly "1"; any other
# value (unset/empty/"0"/garbage) leaves the normal run paths below wholly
# untouched.
# ---------------------------------------------------------------------------
if [ "${REIFY_RUN_ALL_SUBSET_COUNT_ONLY:-}" = "1" ]; then
    _ra_co_matched=0
    for _ra_name in "${_ra_discovered[@]+"${_ra_discovered[@]}"}"; do
        _ra_in_member_subset "$_ra_name" || continue
        _ra_co_matched=$((_ra_co_matched + 1))
    done
    echo "@@REIFY_RUN_ALL_SUBSET_MATCHED=${_ra_co_matched}@@"
    exit 0
fi

# ---------------------------------------------------------------------------
# Per-member budget knobs (task 9441; see the Knobs block above). Resolved
# here, after the count-only probe (which runs no member) and before the
# branch chain, so every path runs its members under them. Shell-local, never
# exported: no member inherits them. Load-bearing, so a malformed value exits
# 64.
# ---------------------------------------------------------------------------
# _ra_resolve_seconds_knob <var> <knob> <default> [<hint>]
#   The one validation of a seconds knob. Sets <var> to the value of the
#   variable named <knob> (<default> when unset or empty), written as a plain
#   decimal: bash arithmetic would read a leading zero as octal, while GNU
#   timeout reads it as decimal. Exits 64 unless the value is a positive
#   integer; <hint>, when given, ends the malformed-value message.
_ra_resolve_seconds_knob() {
    local _raw="${!2:-$3}"
    case "$_raw" in
        ''|*[!0-9]*)
            echo "ERROR: run_all.sh: $2 must be a positive integer number of seconds (got '$_raw')${4:+; $4}" >&2
            exit 64
            ;;
    esac
    [ "$_raw" -ge 1 ] 2>/dev/null || { echo "ERROR: run_all.sh: $2 must be >= 1 (got '$_raw')" >&2; exit 64; }
    printf -v "$1" '%d' "$((10#$_raw))"
}
_ra_resolve_seconds_knob _RA_MEMBER_TIMEOUT REIFY_RUN_ALL_MEMBER_TIMEOUT 1200
_ra_resolve_seconds_knob _RA_MEMBER_KILL_GRACE REIFY_RUN_ALL_MEMBER_KILL_GRACE 30
command -v timeout >/dev/null 2>&1 || {
    echo "ERROR: run_all.sh: the per-member budget needs GNU timeout (coreutils) on PATH" >&2
    exit 1
}

# Reap the member TMPDIRs a SIGKILLed run left behind (task 10372). Once per
# run, in the main shell, before the branch chain spawns any member; never in a
# pool worker. A live run's dirs are leased and kept.
member_tmpdir_reap "${TMPDIR:-/tmp}"

if [ "$SCOPE" = "host-infra" ]; then
    # -------------------------------------------------------------------------
    # H9 host-infra branch (docs/prds/run-all-host-infra-partition.md task H9):
    # runs EXACTLY the declared host-exclusive set (the INVERSE of H3's
    # exclusion) under the H8 Lane-X single-flight flock, serially in the
    # foreground -- host-exclusive tests do real burn/cgroup/reflink work and
    # must never overlap, so no pool, no buffering: each member runs live
    # under the serial policy (_ra_run_serial_member). Deliberately IGNORES
    # REIFY_RUN_ALL_EXCLUDE_HOST_INFRA (_ra_default_scope_members): this is
    # the runner meant to catch exactly the residue that knob moves off the
    # hot path, so the knob must never suppress it too. The flock lib is sourced/acquired
    # ONLY in this branch, so the default/pool/legacy hot paths below never
    # touch the Lane-X lock (H8's inert-on-hot-path safety property).
    # -------------------------------------------------------------------------
    _H9_LANE_X_FLOCK_LIB="$_H2_REPO_ROOT/scripts/lib_lane_x_flock.sh"

    if [ ! -f "$_H9_LANE_X_FLOCK_LIB" ]; then
        echo "ERROR: run_all.sh: --scope host-infra requires the Lane-X flock lib at $_H9_LANE_X_FLOCK_LIB" >&2
        exit 1
    fi

    # shellcheck disable=SC1090
    source "$_H9_LANE_X_FLOCK_LIB"

    # Members = the declared host-exclusive bucket INTERSECT discovered, in
    # discovered order.
    _h9_members=()
    while IFS= read -r _h9_name; do
        _h9_members+=("$_h9_name")
    done < <(_ra_select_bucket keep host-exclusive "${_ra_discovered[@]+"${_ra_discovered[@]}"}")

    # Acquire the Lane-X flock ONCE around the whole serial run (coarse
    # single-flight; PRD §4 #5). Capture the rc with `|| _h9_flock_rc=$?` --
    # NOT `if ! lane_x_flock_acquire; then rc=$?`, which would capture the
    # negation's 0 instead of the acquire failure code (75 contention / 64
    # bad WAIT / 1 missing-flock-or-bad-lock-parent).
    _h9_flock_rc=0
    lane_x_flock_acquire || _h9_flock_rc=$?
    if [ "$_h9_flock_rc" -ne 0 ]; then
        echo "ERROR: run_all.sh: --scope host-infra failed to acquire the Lane-X lock (rc=$_h9_flock_rc)" >&2
        exit "$_h9_flock_rc"
    fi
    # Released explicitly below; _ra_on_exit releases it on any other exit.
    _RA_LANE_X_HELD=1

    discovered=${#_h9_members[@]}
    event_log_emit_run_start "$_RA_RUN_ID" "${SCOPE:-all}" host-infra "$discovered"
    _ra_serial_workdir_create
    _ra_phase_begin serial "${#_h9_members[@]}"
    for _h9_name in "${_h9_members[@]+"${_h9_members[@]}"}"; do
        _ra_run_serial_member "$_RA_SERIAL_WORKDIR" "$_h9_name"
    done
    _ra_phase_finish

    lane_x_flock_release
    _RA_LANE_X_HELD=0
elif [ "${#_ra_member_subset[@]}" -gt 0 ]; then
    # -------------------------------------------------------------------------
    # REIFY_RUN_ALL_MEMBER_SUBSET dedicated serial branch (task #5288; PRD
    # docs/prds/verify-retry-failed-only.md task beta, Sec 4.2/8): on a
    # merge-gate retry, dark-factory names the FAILED members from a prior
    # attempt and this branch runs ONLY those, each live under the serial
    # policy (_ra_run_serial_member), reporting every OTHER discovered member
    # as skipped (acknowledged, never invoked, never a failure). It walks the
    # full _ra_discovered list and decides run-vs-skip with
    # _ra_in_member_subset, the count-only probe's predicate; it never
    # consults REIFY_RUN_ALL_EXCLUDE_HOST_INFRA (subset mode is authoritative)
    # nor the pool/slot_acquire/PSI machinery. SINGLE attempt per named
    # member: the subset run IS dark-factory's retry, so an internal re-retry
    # here would mask a real retry-time failure. It runs ON dark-factory's
    # verify stream, which the one sanitizer chain covers as on every branch.
    # -------------------------------------------------------------------------
    discovered=${#_ra_discovered[@]}
    event_log_emit_run_start "$_RA_RUN_ID" "${SCOPE:-all}" subset "$discovered"
    _ra_serial_workdir_create
    # The matched list is built first, so the phase's start line counts the
    # members it runs, not every member it skip-records.
    _ra_subset_matched=()
    for _ra_subset_base in "${_ra_discovered[@]+"${_ra_discovered[@]}"}"; do
        if _ra_in_member_subset "$_ra_subset_base"; then
            _ra_subset_matched+=("$_ra_subset_base")
        fi
    done
    _ra_phase_begin serial "${#_ra_subset_matched[@]}"
    for _ra_subset_base in "${_ra_discovered[@]+"${_ra_discovered[@]}"}"; do
        if _ra_in_member_subset "$_ra_subset_base"; then
            _ra_run_serial_member "$_RA_SERIAL_WORKDIR" "$_ra_subset_base"
        else
            _ra_record_subset_skip "$_ra_subset_base"
        fi
    done
    _ra_phase_finish

    # Unmatched subset entries: named in the knob but not present in
    # INFRA_DIR (typo/stale retry name) -- a loud stderr WARNING, never a
    # failure; the run must not be sunk by a construction bug in the
    # allow-list itself.
    for _ra_subset_name in "${!_ra_member_subset[@]}"; do
        _ra_subset_found=0
        for _ra_subset_m in "${_ra_subset_matched[@]+"${_ra_subset_matched[@]}"}"; do
            if [ "$_ra_subset_m" = "$_ra_subset_name" ]; then
                _ra_subset_found=1
                break
            fi
        done
        if [ "$_ra_subset_found" -eq 0 ]; then
            echo "WARNING: run_all.sh: REIFY_RUN_ALL_MEMBER_SUBSET member '$_ra_subset_name' not found in $INFRA_DIR (ignored)" >&2
        fi
    done
elif [ "$_H2_POOL_ACTIVE" -eq 1 ]; then
    # -------------------------------------------------------------------------
    # Concurrent pool path.
    # -------------------------------------------------------------------------

    # Resolve the concurrency bound N. anti-#4901: nproc-derived AT RUNTIME,
    # never a frozen host-baked count. esc-4000-39: never load-reduced -- load
    # reactivity is handled softly by the separate PSI gate (step 6) instead.
    if [ -n "${REIFY_RUN_ALL_POOL_CONCURRENCY:-}" ]; then
        _H2_POOL_N="${REIFY_RUN_ALL_POOL_CONCURRENCY}"
        case "$_H2_POOL_N" in
            ''|*[!0-9]*)
                echo "ERROR: run_all.sh: REIFY_RUN_ALL_POOL_CONCURRENCY must be a positive integer (got '${_H2_POOL_N}')" >&2
                exit 64
                ;;
        esac
        [ "$_H2_POOL_N" -ge 1 ] || { echo "ERROR: run_all.sh: REIFY_RUN_ALL_POOL_CONCURRENCY must be >= 1 (got '${_H2_POOL_N}')" >&2; exit 64; }
    else
        _H2_NPROC="$(nproc 2>/dev/null || echo 2)"
        case "$_H2_NPROC" in
            ''|*[!0-9]*) _H2_NPROC=2 ;;
        esac
        _H2_POOL_N=$(( _H2_NPROC / 2 ))
        [ "$_H2_POOL_N" -ge 1 ] || _H2_POOL_N=1
    fi

    # Fixed /tmp base, independent of TMPDIR (task 5145) -- mirrors the
    # scripts/lib_test_semaphore.sh `_test_semaphore_default_lock` resolver's
    # identical policy. Keep both host-global lock defaults in sync if either
    # changes.
    _H2_POOL_LOCK="${REIFY_RUN_ALL_POOL_LOCK:-/tmp/reify-run-all-pool-$(id -u).lock}"

    # Reject non-integer values -- notably slot_acquire's own "unlimited"
    # sentinel (lib_slot_acquire.sh), which it would otherwise honor verbatim
    # as a no-deadline continuous wait. The pool is documented/designed as a
    # SOFT admission that never hangs (admits unslotted on deadline); letting
    # "unlimited" through would silently defeat that guarantee on a
    # wedged/over-subscribed host-global semaphore. Fail fast instead, before
    # any discovery/execution work.
    _ra_resolve_seconds_knob _H2_POOL_WAIT REIFY_RUN_ALL_POOL_WAIT 1800 \
        "the slot_acquire 'unlimited' sentinel is not supported here -- it would defeat the pool's never-hang soft-admission guarantee"

    # Clock-stop reason token for the pool worker's slot_acquire wait (task
    # #5147). Passed as slot_acquire's optional 4th REASON arg so a REAL
    # host-global pool-lock wait emits @@REIFY_CLOCK_{STOP,HEARTBEAT,START}@@
    # markers to stderr (scripts/lib_slot_acquire.sh / lib_clock_stop.sh) --
    # the exact span dark_factory:1916 reads to pause/resume its wall-clock
    # verify-timeout budget; without it a wait against this host-global lock
    # (up to REIFY_RUN_ALL_POOL_WAIT seconds) burns that budget invisibly.
    # `test_slot_starvation` is lib_clock_stop.sh's own REASON VOCABULARY
    # token for "held-slot semaphore wait (lib_slot_acquire.sh)" -- exactly
    # this call site -- reused rather than minting a new one so DF's
    # clock-stop parser already recognizes it. The marker rides the worker
    # subshell's inherited parent stderr (fd 2), NOT the per-member `.out`
    # capture (_ra_run_member's capture redirect is scoped to the member
    # spawn only), so it is never rewritten by _ra_emit_sanitized --
    # by ANY of its rules, clock or slot -- because that function only touches
    # the Phase-3 `.out` re-emission. The same routing is what keeps this
    # worker's @@REIFY_SLOT_TIMEOUT@@ sentinel reaching dark-factory intact
    # even though $_RA_SLOT_SANITIZE rewrites that very prefix in member
    # output; see that rule's own carve-out paragraph above.
    _H2_POOL_CLOCK_REASON="test_slot_starvation"

    # Slot-TIMEOUT reason token for the same wait (task #6024), passed as
    # slot_acquire's optional 5th arg. DELIBERATELY DISTINCT from the clock
    # reason above, and the two must not be collapsed into one:
    #   - the CLOCK reason stays `test_slot_starvation` for the reason stated
    #     above -- DF's clock-stop parser already recognizes that token;
    #   - the TIMEOUT reason is its own value because this pool wait is the ONE
    #     finite-WAIT path absent from dark-factory's grounded basename
    #     allowlist (lib_test_semaphore | cargo-test-occt-gated |
    #     lib_lane_x_flock), so the @@REIFY_SLOT_TIMEOUT@@ sentinel is its only
    #     classification route, and a token shared with the test-semaphore path
    #     would make a starved POOL indistinguishable from a starved test slot.
    # The sentinel rides the inherited parent stderr for the same reason the
    # clock markers do (the `.out` note above) and survives re-emission by
    # design (docs/notes/verify-pipeline-knobs.md).
    _H2_POOL_TIMEOUT_REASON="run_all_pool_starvation"

    # Slot-timeout DISPOSITION for the same wait (slot_acquire's optional 6th
    # arg). `soft` -- not the `fatal` default the three wrapper paths take --
    # because this is the ONLY caller whose rc=75 is not an abort: the worker
    # proceeds unslotted, the member still runs, and run_all still exits 0 (the
    # soft-admission contract asserted at the acquire site below). Without this
    # field the sentinel would be indistinguishable from a genuine starvation
    # abort, so a merely-degraded pool would read on the wire exactly like the
    # infra-hold class task #6024 exists to make identifiable -- inverted.
    # CLOSED (dark-factory task 4212, 2026-08-19): dark-factory's detector now
    # parses this field and gates the SEMAPHORE_TIMEOUT arm on it, so a soft
    # pool deadline in the output of an ALREADY-FAILING verify is no longer
    # misattributed to SEMAPHORE_TIMEOUT -- it falls through to per-tool
    # dispatch instead. Detail: docs/notes/verify-pipeline-knobs.md,
    # "Slot-acquisition-timeout sentinel".
    _H2_POOL_TIMEOUT_DISPOSITION="soft"

    # Slot-timeout record EMITTER for the same wait (slot_acquire's optional
    # 7th arg, task 8685): C2's token for this one finite-WAIT path outside
    # dark-factory's basename allowlist. The derived default would say
    # `run_all.sh`, which hides that this is the pool wait. The worker
    # subshell runs before the member spawn and keeps run_all's env, so the
    # record goes to the PARENT channel (PRD D4).
    _H2_POOL_TIMEOUT_EMITTER="run_all_pool"

    # Phase-1 single-writer progress-heartbeat cadence (task #5130). Pure
    # observability / strictly additive (INV-4): unlike the load-bearing
    # knobs above, a malformed value fails OPEN to 30 instead of exiting --
    # a pure-observability knob must never be able to break the suite.
    _h2_progress_secs="${REIFY_RUN_ALL_PROGRESS_SECS:-30}"
    case "$_h2_progress_secs" in
        ''|*[!0-9]*) _h2_progress_secs=30 ;;
    esac
    [ "$_h2_progress_secs" -ge 1 ] || _h2_progress_secs=30

    # Observability: report the resolved bound before doing any discovery/
    # execution work, mirroring cargo-test-occt-gated.sh's `INFO: ... N=`
    # idiom. Only emitted on the pool path (not the all-serial fallback).
    echo "INFO: run_all.sh pool: N=${_H2_POOL_N} lock=${_H2_POOL_LOCK}" >&2

    # Partition/pool-workdir-setup diagnostic guard (task #5123, esc-5080-9):
    # scoped to exactly this block, cleared right after the workdir setup
    # below -- see _ra_discovery_diag for why. Discovery ran once, above
    # the branch chain; this block starts from its H3-filtered result.
    trap '_ra_discovery_diag "$?" "$LINENO" "$BASH_COMMAND"' ERR

    # -- Partition (pool vs serial; unclassified fail-safes serial) --
    # Content-addressed SKIP engine (task 5273): drop byte-identical mapped
    # members here -- after the H3 exclusion filter, before the pool/serial
    # partition -- so `discovered` and the pool/serial sets below all reflect
    # only the members actually executed this run. Fully inert (every member
    # kept) unless the two-key + state-path gate is satisfied.
    _ra_skip_engine "$INFRA_DIR" "$_RA_INBOUND_ROLE" "${_ra_default_scope_members[@]+"${_ra_default_scope_members[@]}"}"
    _h2_discovered_list=("${_RA_SKIP_KEPT[@]+"${_RA_SKIP_KEPT[@]}"}")

    declare -A _h2_is_pool=()
    while IFS= read -r _h2_name; do
        [ -n "$_h2_name" ] && _h2_is_pool["$_h2_name"]=1
    done < <(classification_bucket pool)

    # W5b (task #5261): membership map for the `intra-run-serial` bucket,
    # mirroring the _h2_is_pool idiom above. Used to extend Phase 2.5's
    # deflake retry to intra-run-serial members (they already run serially
    # in Phase 2, so a same-mode serial re-run is cheap and sound) and to
    # pick Phase 3's truthful attempt-1 label -- see both below. Deliberately
    # NOT used to change the Phase 1/2 partition itself (still driven solely
    # by _h2_is_pool, unchanged).
    declare -A _h2_is_intra_serial=()
    while IFS= read -r _h2_name; do
        [ -n "$_h2_name" ] && _h2_is_intra_serial["$_h2_name"]=1
    done < <(classification_bucket intra-run-serial)

    _h2_pool_members=()
    _h2_serial_members=()
    for _h2_name in "${_h2_discovered_list[@]}"; do
        if [ "${_h2_is_pool[$_h2_name]:-0}" = "1" ]; then
            _h2_pool_members+=("$_h2_name")
        else
            _h2_serial_members+=("$_h2_name")
        fi
    done
    # Only Phase 1's start order follows this; every other phase keeps discovered order.
    mapfile -t _h2_spawn_order < <(spawn_order "$INFRA_DIR" "${_h2_pool_members[@]+"${_h2_pool_members[@]}"}")
    # An order that does not hold each pool member exactly once would drop or
    # double a member, changing a verdict: start in discovered order instead.
    if [ "$(printf '%s\n' "${_h2_spawn_order[@]+"${_h2_spawn_order[@]}"}" | LC_ALL=C sort)" \
        != "$(printf '%s\n' "${_h2_pool_members[@]+"${_h2_pool_members[@]}"}" | LC_ALL=C sort)" ]; then
        echo "WARNING: run_all.sh: spawn_order printed ${#_h2_spawn_order[@]} names that are not the ${#_h2_pool_members[@]} pool members, each once; the pool starts them in discovered order" >&2
        _h2_spawn_order=("${_h2_pool_members[@]+"${_h2_pool_members[@]}"}")
    fi

    discovered="${#_h2_discovered_list[@]}"

    declare -A _h2_index_of=()
    _h2_idx=0
    for _h2_name in "${_h2_discovered_list[@]}"; do
        _h2_idx=$((_h2_idx + 1))
        _h2_index_of["$_h2_name"]=$_h2_idx
    done

    # Removed, with the progress printer stopped, by _ra_on_exit on any exit.
    _H2_WORKDIR="$(mktemp -d "${TMPDIR:-/tmp}/reify-run-all-pool.XXXXXX")"

    # Partition/pool-workdir-setup guard ends here -- clear before
    # the PSI-gate definition and Phases 1-3 so it never wraps them.
    trap - ERR

    event_log_emit_run_start "$_RA_RUN_ID" "${SCOPE:-all}" pool "$discovered"

    # -- PSI soft-gate (parent-side, before each pool spawn) ---------------------
    # Paces pool spawns under sustained CPU pressure without ever reducing N,
    # skipping a test, or blocking indefinitely: bounded by
    # load_tolerant_attempts (auto-extends under host load), then admits
    # regardless (soft, mirrors compile_gate's admit-on-timeout fairness
    # floor). Empty/unreadable avg10 admits immediately (fail-open).
    _h2_psi_gate() {
        [ "${REIFY_RUN_ALL_POOL_PSI_DISABLE:-}" = "1" ] && return 0
        local _proc="${REIFY_RUN_ALL_POOL_PSI_PROC_PATH:-/proc/pressure/cpu}"
        local _threshold="${REIFY_RUN_ALL_POOL_PSI_THRESHOLD:-85}"
        local _attempts
        _attempts="$(load_tolerant_attempts "${REIFY_RUN_ALL_POOL_PSI_ATTEMPTS:-3}")"
        local _avg10 _i=0 _yielded=0
        _avg10="$(cpu_admit_read_avg10 "$_proc")"
        [ -z "$_avg10" ] && return 0
        while awk -v p="$_avg10" -v t="$_threshold" 'BEGIN{exit !(p>=t)}'; do
            [ "$_i" -ge "$_attempts" ] && break
            if [ "$_yielded" -eq 0 ]; then
                echo "INFO: run_all.sh pool: PSI backoff (avg10=${_avg10} >= ${_threshold}) -- yielding before next pool spawn" >&2
                _yielded=1
            fi
            sleep 0.2
            _i=$((_i + 1))
            _avg10="$(cpu_admit_read_avg10 "$_proc")"
            [ -z "$_avg10" ] && return 0
        done
        return 0
    }

    # -- Fork-EAGAIN degrade path (task #5129, esc-3848) -------------------------
    # A real async `( ) &` fork EAGAIN is uncatchable/fatal in bash (verified
    # empirically on this host, bash 5.2: the shell prints "fork: Resource
    # temporarily unavailable" and exits 254 regardless of `set +e`/
    # `|| rc=$?`) -- reproducing it requires exhausting the host's process
    # limit, which would also kill the test harness. The bounded `wait -n`
    # throttle above is therefore the REAL fork-storm defense; this helper
    # makes the graceful single-member degrade contract explicit and
    # deterministically testable via the REIFY_RUN_ALL_POOL_FORK_FAIL_MEMBER
    # fault-injection seam below (also the landing spot for any future
    # catchable spawn-failure signal). Routes the failure through the
    # EXISTING per-member .out/.rc protocol so Phases 2/2.5/3 (serial retry,
    # FLAKY ledger, discovered-order replay) consume it unchanged (INV-2).
    _h2_degrade_member() {
        local _name="$1" _idx="$2"
        echo "ERROR: run_all.sh pool: fork() EAGAIN for ${_name} under load -- degrading this member to a failure (esc-3848 class; suite continues)" >&2
        echo "run_all.sh pool: fork() EAGAIN for ${_name} -- degraded to a failure" > "$_H2_WORKDIR/${_idx}.out"
        _ra_write_rc "$_H2_WORKDIR/${_idx}.rc" 1
    }

    # -- Phase 1: pool (concurrent, bounded by the host-global semaphore) --------
    # Bounded worker-pool throttle (task #5129, esc-5029/3848 fork-storm): cap
    # the number of LIVE worker SHELLS at _H2_POOL_N (the same resolved pool
    # concurrency bound slot_acquire uses below -- no new constant). This
    # bounds the PARENT's own fork footprint; slot_acquire remains the
    # host-global concurrency gate inside the worker body, unchanged (INV-1).
    #
    # `wait -n` is given the explicit `_h2_pids` list (not called bare) so it
    # only ever reaps OUR worker shells. Argument-less `wait -n` waits for the
    # next job of ANY kind to change state -- including the parent's earlier
    # `< <(classification_discovered_set ...)` / `< <(classification_bucket
    # pool)` process-substitution subshells above, which bash keeps in the
    # same internal wait-list until explicitly reaped. If one of those were
    # still unreaped here, a bare `wait -n` could consume it instead of a
    # worker, silently letting the pool exceed _H2_POOL_N. Passing
    # "${_h2_pids[@]}" closes that gap.
    #
    # The live count is NOT derived by assuming "one wait -n call reaps
    # exactly one entry, so decrement by 1": _h2_pids accumulates every pid
    # ever spawned and is never pruned, so a throttled run hands `wait -n` a
    # growing mix of live and already-reaped pids. This repo pins no minimum
    # bash version (hence the `[@]+` empty-array guards on _ra_discovered),
    # and whether `wait -n <ids>` tolerates already-reaped ids in that list
    # and keeps blocking for a live one, vs. returning early the moment it
    # hits an id it no longer recognizes, is exactly the kind of edge case
    # that has differed across bash releases --
    # trusting a fixed decrement would let the live count silently drift
    # under an untested bash, over-spawning past _H2_POOL_N without any
    # signal. Instead `wait -n` is used ONLY as a blocking wake-up; the live
    # set itself is always re-derived from the shell's own job table via
    # `jobs -rp` (running jobs' pids), which reflects bash's SIGCHLD-driven
    # Running/Done bookkeeping directly and needs no id-list tolerance at
    # all -- verified empirically on this host (bash 5.2) across repeated
    # stress runs (N in {1,3,5}, up to 50 members): peak never exceeded N.
    # Worst case on a bash where `wait -n` itself returns early on a stale
    # id, this spins re-checking `jobs -rp` rather than silently
    # over-spawning -- safe, just not maximally efficient.
    _h2_pids=()
    _h2_peak=0

    # Single-writer Phase-1 progress heartbeat (task #5130, PRD
    # run-all-pool-contention-tiering-fix.md §9 L2): exactly ONE background
    # printer, started only when there is at least one pool member, counting
    # completed members via the existing per-member .rc protocol. MUST be
    # disowned immediately -- the L1 throttle re-derives its live-worker set
    # from `jobs -rp` (below) and this phase ends with `wait "${_h2_pids[@]}"`;
    # a non-disowned forever-looping printer would inflate _h2_peak (breaking
    # Test 20's peak<=N) and would be FATALLY joined by that terminal `wait`,
    # hanging the whole suite. `disown` removes it from the shell job table
    # (invisible to both `jobs -rp` and `wait`) while it stays killable via
    # the saved PID (killed right after the Phase-1 join below). Sleeps-FIRST:
    # a pool finishing inside one interval is killed mid-sleep and never
    # prints (see the REIFY_RUN_ALL_PROGRESS_SECS Knobs doc above).
    if [ "${#_h2_pool_members[@]}" -gt 0 ]; then
        _h2_progress_start=$(date +%s)
        (
            set +e +o pipefail
            # 1s-sliced sleep (NOT a single `sleep "$_h2_progress_secs"`): a
            # killed shell does not kill its own in-flight `sleep` CHILD
            # process, which would otherwise linger as an orphan holding
            # this subshell's inherited stdout/stderr open for up to the
            # full interval -- and any caller reading run_all.sh's output
            # through a pipe (command substitution, `| tee`, dark-factory's
            # own subprocess capture) blocks on read-until-EOF until that
            # orphan finally exits. Slicing bounds that post-kill orphan
            # lifetime to ~1s regardless of how large the interval is
            # configured, instead of hanging the caller for the whole
            # interval (e.g. up to 3600s at the ceiling exercised by
            # Test 22's fast-pool fixture).
            # Also stops once run_all's main shell ($$, here as in the
            # parent) is gone: a SIGKILL'd run_all runs no cleanup, so its
            # workdir outlives it.
            _h2_slept=0
            while [ -d "$_H2_WORKDIR" ] && kill -0 "$$" 2>/dev/null; do
                sleep 1
                _h2_slept=$((_h2_slept + 1))
                if [ "$_h2_slept" -ge "$_h2_progress_secs" ]; then
                    _h2_slept=0
                    _done=$(find "$_H2_WORKDIR" -maxdepth 1 -name '*.rc' ! -name '*.retry.rc' 2>/dev/null | wc -l | tr -d ' ')
                    _elapsed=$(( $(date +%s) - _h2_progress_start ))
                    echo "INFO: run_all.sh pool progress: ${_done}/${#_h2_pool_members[@]} complete, elapsed ${_elapsed}s" >&2
                fi
            done
        ) &
        _h2_progress_pid=$!
        disown 2>/dev/null || true
    fi

    _ra_phase_begin pool "${#_h2_pool_members[@]}"
    for _h2_name in "${_h2_spawn_order[@]+"${_h2_spawn_order[@]}"}"; do
        _h2_i="${_h2_index_of[$_h2_name]}"

        # Fault-injection seam (test-only, esc-3848 class): degrade this ONE
        # member instead of spawning it -- see _h2_degrade_member above.
        if [ -n "${REIFY_RUN_ALL_POOL_FORK_FAIL_MEMBER:-}" ] && [ "$_h2_name" = "$REIFY_RUN_ALL_POOL_FORK_FAIL_MEMBER" ]; then
            _h2_degrade_member "$_h2_name" "$_h2_i"
            continue
        fi

        while [ "${#_h2_pids[@]}" -ge "$_H2_POOL_N" ]; do
            wait -n "${_h2_pids[@]}" 2>/dev/null || true
            _h2_pids=()
            while IFS= read -r _h2_p; do
                [ -n "$_h2_p" ] && _h2_pids+=("$_h2_p")
            done < <(jobs -rp)
        done
        _h2_psi_gate
        (
            _h2_slot_rc=0
            # Soft acquire: on deadline (75) proceed unslotted -- never skip a
            # test, never hang. slot_acquire itself already closes FD 9 on
            # every failed attempt, so no held-slot cleanup is needed here.
            event_log_clock_ns _h2_queued
            slot_acquire "$_H2_POOL_LOCK" "$_H2_POOL_N" "$_H2_POOL_WAIT" "$_H2_POOL_CLOCK_REASON" "$_H2_POOL_TIMEOUT_REASON" "$_H2_POOL_TIMEOUT_DISPOSITION" "$_H2_POOL_TIMEOUT_EMITTER" || _h2_slot_rc=$?
            _ra_run_member "$_h2_name" "$_H2_WORKDIR/${_h2_i}.out" "$_H2_WORKDIR/${_h2_i}.rc" capture 1 "$_h2_queued"
            if [ "$_h2_slot_rc" -eq 0 ]; then
                exec 9>&-
            fi
            exit 0
        ) &
        _h2_pids+=($!)
        [ "${#_h2_pids[@]}" -gt "$_h2_peak" ] && _h2_peak="${#_h2_pids[@]}"
    done
    if [ "${#_h2_pids[@]}" -gt 0 ]; then
        wait "${_h2_pids[@]}" 2>/dev/null || true
    fi
    _ra_phase_finish

    # W4e primary check point (task #5261): _H2_WORKDIR lives under TMPDIR
    # (/tmp), so it survives an INFRA_DIR deletion and the Phase-1 join above
    # always completes even when the worktree was gutted mid-pool -- this is
    # the first point after that join where we can tell. Checking here emits
    # ONE marker instead of letting Phase 2/2.5/3 emit N per-member FAILED
    # lines. See _ra_interrupt_if_worktree_gone above.
    _ra_interrupt_if_worktree_gone

    # Stop the single-writer progress printer now that Phase 1 has joined --
    # disowned above, so it is invisible to `jobs -rp`/`wait` and must be
    # stopped explicitly via its saved PID (task #5130). This is the primary
    # stop path; _ra_on_exit is the backstop for a
    # signal-driven exit that never reaches this line.
    [ -n "${_h2_progress_pid:-}" ] && kill "$_h2_progress_pid" 2>/dev/null || true
    if [ "${#_h2_pool_members[@]}" -gt 0 ]; then
        echo "INFO: run_all.sh pool: Phase-1 peak concurrent worker shells=${_h2_peak} (limit ${_H2_POOL_N})" >&2
    fi

    # -- Phase 2: serial (foreground, one at a time, discovered order) -----------
    _ra_phase_begin serial "${#_h2_serial_members[@]}"
    for _h2_name in "${_h2_serial_members[@]}"; do
        _ra_interrupt_if_worktree_gone
        _h2_i="${_h2_index_of[$_h2_name]}"
        _ra_run_member "$_h2_name" "$_H2_WORKDIR/${_h2_i}.out" "$_H2_WORKDIR/${_h2_i}.rc" capture 1
    done
    _ra_phase_finish

    # -- Phase 2.5: serial retry-once of failed pool/intra-run-serial members
    # (deflake) --------------------------------------------------------------
    # Re-run each FAILED pool-OR-intra-run-serial member ONCE, serially, in
    # the foreground, AFTER both the concurrent pool (Phase 1) and serial
    # (Phase 2) phases have finished -- the quietest point of the run for
    # host load. Pool members are hermetic by classification (H2/4924), so
    # re-running one is side-effect-free; intra-run-serial members already
    # run serially in Phase 2 (task #5261, W5b), so a same-mode serial
    # re-run is likewise cheap and side-effect-free by classification.
    # host-exclusive members (real burn/cgroup/reflink work, non-hermetic)
    # and any UNCLASSIFIED fail-safe-serial member are deliberately EXCLUDED
    # -- re-running either risks host side effects or has unknown re-run
    # safety, so they keep the single-attempt contract. A member that passes
    # on retry is NOT counted as a failure (flaky_names, not
    # failed_names/failures) -- see Phase 3 below; a member that fails twice
    # keeps the exact existing FAILED contract. Exactly ONE retry per failed
    # eligible member; no slot_acquire/PSI gate (already serial).
    # A member that hit its budget is NOT retried (task 9441): a retry could
    # spend another whole budget here and push the run back toward the merge
    # envelope, turning a named FAILED into an anonymous INTERRUPTED.
    # The retry list is built first, so the phase's start line can count it.
    declare -A _h2_retried=()
    _h2_retry_members=()
    for _h2_name in "${_h2_discovered_list[@]}"; do
        if [ "${_h2_is_pool[$_h2_name]:-0}" != "1" ] && [ "${_h2_is_intra_serial[$_h2_name]:-0}" != "1" ]; then
            continue
        fi
        _h2_i="${_h2_index_of[$_h2_name]}"
        [ "$(_ra_read_rc "$_H2_WORKDIR/${_h2_i}.rc")" -eq 0 ] && continue
        if [ -e "$(_ra_timeout_file "$_H2_WORKDIR/${_h2_i}.out")" ]; then
            echo "INFO: run_all.sh: not retrying $_h2_name -- it exceeded its ${_RA_MEMBER_TIMEOUT}s budget" >&2
            continue
        fi
        _h2_retry_members+=("$_h2_name")
    done
    _ra_phase_begin retry "${#_h2_retry_members[@]}"
    for _h2_name in "${_h2_retry_members[@]+"${_h2_retry_members[@]}"}"; do
        _h2_i="${_h2_index_of[$_h2_name]}"
        _ra_phase_log retry retrying "member=$_h2_name"
        _ra_run_member "$_h2_name" "$_H2_WORKDIR/${_h2_i}.retry.out" "$_H2_WORKDIR/${_h2_i}.retry.rc" capture 2
        _h2_retried["$_h2_name"]=1
    done
    _ra_phase_finish

    # -- Phase 3: emit (discovered/sorted order -- preserves the output contract) --
    _ra_phase_begin report "${#_h2_discovered_list[@]}"
    for _h2_name in "${_h2_discovered_list[@]}"; do
        _ra_interrupt_if_worktree_gone
        _h2_w="$_H2_WORKDIR/${_h2_index_of[$_h2_name]}"
        _ra_emit_member_header "$_h2_name"
        if [ "${_h2_retried[$_h2_name]:-0}" = "1" ]; then
            # A retried intra-run-serial member's first attempt ran serially
            # in Phase 2, not in the pool (task #5261, W5b).
            if [ "${_h2_is_pool[$_h2_name]:-0}" = "1" ]; then
                _h2_attempt1_label="concurrent pool"
            else
                _h2_attempt1_label="serial"
            fi
            _ra_replay_member "$_h2_name" "$_h2_w.retry.out" --retried "$_h2_w.out" "$_h2_attempt1_label"
            _ra_record_result "$_h2_name" "$(_ra_read_rc "$_h2_w.retry.rc")" "$_h2_w.retry.out" --retried
        else
            _ra_replay_member "$_h2_name" "$_h2_w.out"
            _ra_record_result "$_h2_name" "$(_ra_read_rc "$_h2_w.rc")" "$_h2_w.out"
        fi
    done
    _ra_phase_end_text
else
    # -------------------------------------------------------------------------
    # Legacy all-serial fallback: the pool's members, in the pool's order, run
    # one at a time, each live under the serial policy (_ra_run_serial_member).
    # -------------------------------------------------------------------------
    discovered=${#_ra_default_scope_members[@]}
    event_log_emit_run_start "$_RA_RUN_ID" "${SCOPE:-all}" serial "$discovered"
    _ra_serial_workdir_create
    _ra_phase_begin serial "$discovered"
    for _ra_legacy_name in "${_ra_default_scope_members[@]+"${_ra_default_scope_members[@]}"}"; do
        _ra_run_serial_member "$_RA_SERIAL_WORKDIR" "$_ra_legacy_name"
    done
    _ra_phase_finish
fi

# W4e final backstop (task #5261): covers a nuke on the very last member,
# which no subsequent loop iteration would otherwise catch (there is no
# "next" top-of-loop check to fire). Common to every branch -- placed once,
# here, immediately before the Summary block.
_ra_interrupt_if_worktree_gone

echo ""
if [ "${#flaky_names[@]}" -gt 0 ]; then
    echo "=== Summary: $discovered discovered, $failures failed, ${#flaky_names[@]} flaky-retried ==="
elif [ "${#member_subset_skipped[@]}" -gt 0 ]; then
    echo "=== Summary: $discovered discovered, $failures failed, ${#member_subset_skipped[@]} member-subset-skipped ==="
else
    echo "=== Summary: $discovered discovered, $failures failed ==="
fi
if [ "${#failed_names[@]}" -gt 0 ]; then
    echo "=== FAILED: ${failed_names[*]} ==="
    printf 'FAILED %s\n' "${failed_names[*]}"
    # Re-emit each failed member's bounded structured/assertion FAIL-detail
    # (task #5329) so the merge-gate block reason names the offending
    # file/reason verbatim -- see _ra_collect_fail_detail/_ra_emit_fail_detail
    # above. No-op per-name when nothing was collected (a signal-less failing
    # test).
    for _ra_fn in "${failed_names[@]}"; do
        _ra_emit_fail_detail "$_ra_fn"
    done
fi
if [ "${#flaky_names[@]}" -gt 0 ]; then
    echo "=== FLAKY (passed on serial retry): ${flaky_names[*]} ==="
    # FLAKY ledger (task #5142): persist each emission for durable
    # cross-run triage -- observability only, never touches exit code or
    # any stdout line above (_ra_flaky_ledger_append is fail-open).
    for _ra_flaky_name in "${flaky_names[@]}"; do
        _ra_flaky_ledger_append "$_RA_FLAKY_LEDGER" "$INFRA_DIR" "$_RA_INBOUND_ROLE" "$_RA_RUN_ID" "$_ra_flaky_name"
    done
    # Chronic-offender scan (task #5142): append-all-THEN-scan-all so the
    # current run's just-appended lines are included in the window (a member
    # can cross the threshold on the very run that reports it). Stderr-only,
    # exit code untouched -- see _ra_flaky_chronic_check.
    for _ra_flaky_name in "${flaky_names[@]}"; do
        _ra_flaky_chronic_check "$_RA_FLAKY_LEDGER" "$_ra_chronic_n" "$_ra_chronic_m" "$_ra_flaky_name"
    done
fi
_ra_emit_run_finish false "$failures" "${failed_names[@]+"${failed_names[@]}"}"

# Post-run content-skip ledger advance (task 5273, step-12): green shas advance
# only on an all-pass ACTIVE run; a no-op for every inert/failed run.
_ra_skip_state_write "$failures"

if [ "$failures" -eq 0 ]; then
    exit 0
else
    exit 1
fi
