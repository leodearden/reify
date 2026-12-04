#!/usr/bin/env bash
# scripts/lib_test_semaphore.sh — N-slot counting semaphore for the TEST-EXECUTION phase.
#
# Designed to be sourced by callers (e.g. verify.sh/β) that need to hold a
# test-run slot across multiple passes, AND directly executable as a wrapper
# (the main-guard at the end enables `./scripts/lib_test_semaphore.sh cmd...`).
#
# FUNCTIONS (defined when sourced):
#   test_semaphore_acquire [--admission-exempt 0|1]
#                           — open+flock a slot on FD 9; return 0 on success,
#                             75 (EX_TEMPFAIL) on deadline, 64 on bad args.
#                             The exemption decision: an explicit
#                             --admission-exempt wins (1 bypasses, 0 acquires
#                             whatever the role); absent, DF_VERIFY_ROLE=merge
#                             bypasses.  The bypass line names the role.
#                             All functions return (never exit) so a sourcing
#                             shell decides what to do on failure.
#   test_semaphore_release  — close FD 9 (no-op if not held).
#   test_semaphore_run CMD  — acquire → run CMD with FD 9 closed (9<&-) →
#                             release; propagates CMD's exit code.
#
# KNOBS (environment variables):
#   REIFY_TEST_SEMAPHORE_DISABLE      set to 1 for a total bypass (no slot acquired)
#   REIFY_TEST_SEMAPHORE_CONCURRENCY  N slot count (default 1, must be positive int)
#   REIFY_TEST_SEMAPHORE_LOCK         base path for slot files
#                                     default: /tmp/reify-test-semaphore-$(id -u).lock
#                                     -- a FIXED host-global path, independent of
#                                     TMPDIR, so a caller-private TMPDIR (a common
#                                     per-lane isolation pattern) cannot fork the
#                                     lock namespace (task 5145).
#   REIFY_TEST_SEMAPHORE_WAIT         max seconds to wait for a slot, OR the sentinel
#                                     "unlimited" (case-insensitive, THE DEFAULT) for a
#                                     continuous blocking wait with no deadline (clock-stop
#                                     mode, PRD §3 option c).
#                                     PRD §5 D5's "keep FINITE until dark_factory:1916
#                                     deploys (task 4838)" gating is SPENT: the seam
#                                     deployed 2026-06-27, so a contended wait heartbeats
#                                     and its span is excluded from
#                                     verify_command_timeout_secs rather than counting
#                                     against it.  The default is "unlimited" and NOT a
#                                     finite number because this value must hold for
#                                     EVERY caller, not just orchestrator-spawned ones:
#                                     dark-factory-orchestrator.yaml's verify_env reaches
#                                     only the verify subprocesses the orchestrator
#                                     spawns, so while this defaulted to 1800 a manual
#                                     gate (the /unblock `verify.sh all --scope all
#                                     --profile both` shape) still burned a finite
#                                     deadline and exited 75 -- discarding a completed
#                                     compile -- with no external timeout for the
#                                     clock-stop markers to pause (task 6393).
#                                     A finite value is still honoured when set
#                                     explicitly, which is what every infra test does.
#                                     PARITY: tests/infra/test_verify_admission_knob_parity.sh
#                                     requires this default and the verify_env value to
#                                     MATCH -- retune both together, never one alone.
#   REIFY_CLOCK_HEARTBEAT_SECS        interval between @@REIFY_CLOCK_HEARTBEAT@@ emissions
#                                     (default 30s; set to a small value in tests)
#
# β-side contract (when verify.sh holds the slot across multiple passes):
#   source this lib, call test_semaphore_acquire or test_semaphore_run.
#   When holding the slot across passes via acquire/release, each pass MUST
#   run with FD 9 closed: `<cmd> 9<&-`. test_semaphore_run already does this.
#   See the 2026-04-20 wedge class in cargo-test-occt-gated.sh:43-55.
#
# Direct-exec usage (standalone / mechanism test driver):
#   REIFY_TEST_SEMAPHORE_LOCK=/tmp/my.lock \
#   REIFY_TEST_SEMAPHORE_CONCURRENCY=2      \
#     ./scripts/lib_test_semaphore.sh cargo nextest run ...
#
# Holder arm (the Python executor's slot holder, S18 ε #9101):
#   ./scripts/lib_test_semaphore.sh --hold [--admission-exempt 0|1]
#   Acquires through test_semaphore_acquire (the flag passes through), then
#   writes exactly one `held` line to stdout and blocks reading stdin.  EOF on
#   stdin releases the slot and exits 0.  A failed acquire exits with the
#   lib's code (75/64/1) and writes nothing to stdout.  An unknown option or a
#   missing or bad value exits 64 with a Usage line on stderr.

# Source guard — prevent double-sourcing.
if [ "${_REIFY_LIB_TEST_SEMAPHORE_SH_SOURCED:-}" = "1" ]; then
    return 0 2>/dev/null || true
fi
_REIFY_LIB_TEST_SEMAPHORE_SH_SOURCED=1

# Source the shared slot-acquire core (mechanism-only; contains slot_acquire
# and slot_emit_event).  CWD-independent via BASH_SOURCE resolution so this
# works whether sourced by verify.sh (from REPO_ROOT) or run directly.
_TEST_SEMAPHORE_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ -f "$_TEST_SEMAPHORE_LIB_DIR/lib_slot_acquire.sh" ] || { echo "lib_test_semaphore.sh: ERROR — scripts/lib_slot_acquire.sh not found next to lib_test_semaphore.sh" >&2; return 1 2>/dev/null || exit 1; }
source "$_TEST_SEMAPHORE_LIB_DIR/lib_slot_acquire.sh"

# Internal flag: set to 1 when a slot is successfully acquired.
_REIFY_TEST_SEMAPHORE_HELD=0

# ---------------------------------------------------------------------------
# _test_semaphore_default_lock
#   Pure resolver for the default REIFY_TEST_SEMAPHORE_LOCK base path: a
#   FIXED host-global /tmp literal, independent of TMPDIR (task 5145) -- see
#   the REIFY_TEST_SEMAPHORE_LOCK KNOB doc above. No I/O side effects (no
#   flock, no acquire), so it is safe to call directly from tests.
#   DRIFT-GUARD: tests/infra/run_all.sh's `_H2_POOL_LOCK` mirrors this exact
#   "fixed /tmp, TMPDIR-independent" policy for its own pool lock (as an
#   inline literal, not a resolver -- see that site's comment for why). Keep
#   both host-global lock defaults in sync if either changes.
# ---------------------------------------------------------------------------
_test_semaphore_default_lock() {
    printf '%s' "/tmp/reify-test-semaphore-$(id -u).lock"
}

# ---------------------------------------------------------------------------
# test_semaphore_acquire
#   Acquire one slot from the N-slot counting semaphore.
#   On success, FD 9 is held open (exclusive flock) in the calling process.
#   All early-return paths that do NOT acquire a slot leave FD 9 closed and
#   _REIFY_TEST_SEMAPHORE_HELD=0 so test_semaphore_release is a safe no-op.
# ---------------------------------------------------------------------------
test_semaphore_acquire() {
    # (0) The exemption: an explicit --admission-exempt wins; absent, the role decides.
    local _exempt
    if [ "$#" -eq 0 ]; then
        if [ "${DF_VERIFY_ROLE:-task}" = "merge" ]; then _exempt=1; else _exempt=0; fi
    elif [ "$#" -eq 2 ] && [ "$1" = "--admission-exempt" ]; then
        case "$2" in
            0|1) _exempt="$2" ;;
            *)
                echo "lib_test_semaphore.sh: ERROR — invalid --admission-exempt '${2}' (want 0|1)" >&2
                return 64
                ;;
        esac
    else
        echo "lib_test_semaphore.sh: ERROR — usage: test_semaphore_acquire [--admission-exempt 0|1]" >&2
        return 64
    fi

    # (1) DISABLE bypass — total bypass: no slot acquired, no wait.
    if [ "${REIFY_TEST_SEMAPHORE_DISABLE:-}" = "1" ]; then
        echo "lib_test_semaphore.sh: disabled (REIFY_TEST_SEMAPHORE_DISABLE=1) — no slot acquired" >&2
        return 0
    fi

    # (2) Exempt bypass — skip acquisition; mirrors cpu_admit's exemption in cpu-admit.sh.
    if [ "$_exempt" = "1" ]; then
        echo "lib_test_semaphore.sh: bypass (role=${DF_VERIFY_ROLE:-task}) — no slot acquired" >&2
        return 0
    fi

    # Resolve knobs.
    local LOCK N WAIT
    LOCK="${REIFY_TEST_SEMAPHORE_LOCK:-$(_test_semaphore_default_lock)}"
    N="${REIFY_TEST_SEMAPHORE_CONCURRENCY:-1}"
    WAIT="${REIFY_TEST_SEMAPHORE_WAIT:-unlimited}"

    # Validate N is a positive integer.
    case "$N" in
        ''|*[!0-9]*)
            echo "lib_test_semaphore.sh: REIFY_TEST_SEMAPHORE_CONCURRENCY must be a positive integer (got '${N}')" >&2
            return 64
            ;;
    esac
    if [ "$N" -lt 1 ]; then
        echo "lib_test_semaphore.sh: REIFY_TEST_SEMAPHORE_CONCURRENCY must be >= 1 (got '${N}')" >&2
        return 64
    fi

    # Validate WAIT: must be a non-negative integer OR the sentinel "unlimited"
    # (case-insensitive).  A non-numeric, non-sentinel value would silently corrupt
    # the bash arithmetic _deadline=$(( _start + WAIT )) in lib_slot_acquire.sh
    # (exit status 1 from (( )) → noisy spin until WAIT).  "unlimited" passes
    # through to slot_acquire which detects it before the deadline arithmetic.
    local _wait_is_unlimited=0
    case "$WAIT" in
        [Uu][Nn][Ll][Ii][Mm][Ii][Tt][Ee][Dd]) _wait_is_unlimited=1 ;;
    esac
    if [ "$_wait_is_unlimited" -eq 0 ]; then
        case "$WAIT" in
            ''|*[!0-9]*)
                echo "lib_test_semaphore.sh: REIFY_TEST_SEMAPHORE_WAIT must be a non-negative integer or 'unlimited' (got '${WAIT}')" >&2
                return 64
                ;;
        esac
    fi

    # Preflight: flock is required for slot acquisition.  The main-guard also
    # checks this for direct-exec usage, but the sourced path (verify.sh/β) must
    # fail fast here too — without this check a missing flock causes every
    # `flock -xn 9` to return 127 (treated as "slot busy"), spinning until
    # REIFY_TEST_SEMAPHORE_WAIT (default 1800s) elapses with no diagnostic.
    # Mirrors cargo-test-occt-gated.sh:100-104.
    if ! command -v flock >/dev/null 2>&1; then
        echo "lib_test_semaphore.sh: flock not found on PATH — cannot acquire test slot" >&2
        return 1
    fi

    # Validate lock parent directory.
    local _LOCK_PARENT
    _LOCK_PARENT="$(dirname "$LOCK")"
    if [ ! -d "$_LOCK_PARENT" ]; then
        echo "lib_test_semaphore.sh: lock parent directory '${_LOCK_PARENT}' does not exist (REIFY_TEST_SEMAPHORE_LOCK='${LOCK}')" >&2
        return 1
    fi
    if [ ! -w "$_LOCK_PARENT" ]; then
        echo "lib_test_semaphore.sh: lock parent directory '${_LOCK_PARENT}' is not writable (REIFY_TEST_SEMAPHORE_LOCK='${LOCK}')" >&2
        return 1
    fi

    # N-slot shuffle-acquire loop — delegated to scripts/lib_slot_acquire.sh.
    # slot_acquire() is the single source of truth for the shuffle/deadline/
    # FD-9 mechanism; both this lib and scripts/cargo-test-occt-gated.sh source
    # it.  Bug fixes to the acquire loop go in lib_slot_acquire.sh only.
    #
    # Pass reason="test_slot_starvation" as the 4th arg so slot_acquire emits
    # @@REIFY_CLOCK_*@@ markers on any contended wait (PRD §3, reason vocabulary).
    # Markers are only emitted when an actual wait occurs (first immediate acquire
    # fails), so uncontended fast-path acquires stay silent.
    # The 5th TIMEOUT_REASON repeats the token the ${REASON:-...} fallback would
    # already yield — deliberately. Explicit-at-every-site means one grep over
    # the call sites enumerates every token a consumer can observe, and it stops
    # a future edit to the CLOCK reason from silently changing the TIMEOUT
    # reason, which is a cross-repo wire value.
    if slot_acquire "$LOCK" "$N" "$WAIT" "test_slot_starvation" "test_slot_starvation"; then
        _REIFY_TEST_SEMAPHORE_HELD=1
        echo "lib_test_semaphore.sh: acquired test slot (slot ${SLOT_ACQUIRE_SLOT}/${N}) after ${SLOT_ACQUIRE_ELAPSED}s (LOCK=${LOCK})" >&2
        return 0
    else
        local _rc=$?
        if [ "$_rc" -eq 75 ]; then
            local _wait_desc="$WAIT"
            [ "$_wait_is_unlimited" -eq 1 ] && _wait_desc="unlimited"
            echo "lib_test_semaphore.sh: failed to acquire test slot within ${_wait_desc}s (LOCK=${LOCK}, N=${N})" >&2
        fi
        return $_rc
    fi
}

# ---------------------------------------------------------------------------
# test_semaphore_release
#   Release the held slot by closing FD 9.  No-op if not held.
# ---------------------------------------------------------------------------
test_semaphore_release() {
    if [ "${_REIFY_TEST_SEMAPHORE_HELD:-0}" = "1" ]; then
        # Emit RELEASE BEFORE closing FD 9: a waiting process cannot win
        # flock -xn 9 until FD 9 is closed, so ts(RELEASE) < ts(next ACQUIRE)
        # is guaranteed — the causal ordering invariant for the R technique.
        slot_emit_event RELEASE
        exec 9>&-
        _REIFY_TEST_SEMAPHORE_HELD=0
    fi
}

# ---------------------------------------------------------------------------
# test_semaphore_run CMD [ARGS...]
#   Acquire a slot, run CMD with FD 9 closed (9<&- prevents daemon inheritance),
#   release the slot, return CMD's exit code.
# ---------------------------------------------------------------------------
test_semaphore_run() {
    test_semaphore_acquire || return $?
    local _rc=0
    "$@" 9<&- || _rc=$?
    test_semaphore_release
    return $_rc
}

# ---------------------------------------------------------------------------
# Main-guard: when executed directly, enable strict mode and run the wrapper.
# ---------------------------------------------------------------------------
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    set -euo pipefail

    if ! command -v flock >/dev/null 2>&1; then
        echo "ERROR: lib_test_semaphore.sh requires flock (util-linux) but it was not found on PATH." >&2
        exit 1
    fi

    if [ "$#" -eq 0 ]; then
        echo "Usage: $(basename "$0") CMD [ARGS...]" >&2
        exit 64
    fi

    if [ "$1" = "--hold" ]; then
        shift
        _hold_usage="Usage: $(basename "$0") --hold [--admission-exempt 0|1]"
        if [ "$#" -ne 0 ]; then
            if [ "$#" -ne 2 ] || [ "$1" != "--admission-exempt" ]; then
                echo "$_hold_usage" >&2
                exit 64
            fi
            case "$2" in
                0|1) ;;
                *) echo "$_hold_usage" >&2; exit 64 ;;
            esac
        fi
        _hold_rc=0
        test_semaphore_acquire "$@" || _hold_rc=$?
        if [ "$_hold_rc" -ne 0 ]; then
            exit "$_hold_rc"
        fi
        trap test_semaphore_release EXIT
        printf 'held\n'
        read -r _ || true
        test_semaphore_release
        exit 0
    fi

    test_semaphore_run "$@"
    exit $?
fi
