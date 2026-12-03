#!/usr/bin/env bash
# scripts/cpu-admit.sh — shared PSI-admission core for Reify.
#
# Designed to be sourced by verify.sh (psi_gate / compile_gate wrappers) AND
# directly executable as `cpu-admit.sh <mode>` (agent cargo shim β and tests).
# Structure mirrors scripts/lib_test_semaphore.sh: source-guard + function defs
# + main-guard.
#
# FUNCTIONS (defined when sourced):
#   cpu_admit_read_avg10 <proc_path>
#       Parse avg10 from a /proc/pressure/cpu-formatted file.  Echoes the
#       numeric string (e.g. "42.50") on success; echoes "" on any error.
#       Moved verbatim from verify.sh _psi_read_avg10.
#
#   cpu_admit <mode>
#       Unified PSI-admission gate.  mode must be 'admit' or 'requeue'.
#       Returns 0 on pass, 75 (EX_TEMPFAIL) on requeue-timeout, 64 on bad mode.
#       Caller sets _ca_* variables (see CONTRACT below) before calling.
#
# CALLER CONTRACT (_ca_* variables — set by calling function before cpu_admit):
#   _ca_threshold          avg10 ceiling (numeric %, no nproc constant; host-portable)
#   _ca_max_wait           timeout in seconds, OR the sentinel "unlimited" (case-insensitive)
#                          for a continuous blocking wait (clock-stop mode, PRD §3 option c).
#                          In admit mode (task 4920) the wait is ALWAYS continuous/unlimited
#                          once a clock reason is set — every production caller sets one, so
#                          a numeric _ca_max_wait is inoperative for admit's hold (retained
#                          only as the fallback value substituted by the reason-less-admit
#                          guard; see BEHAVIOR below). The explicit "unlimited" sentinel is
#                          meaningful only in requeue mode (with a non-empty _ca_clock_reason);
#                          requeue's deadline is otherwise numeric.
#   _ca_poll               recheck interval in seconds (clamped to >= 1 internally)
#   _ca_proc_path          PSI source path (typically /proc/pressure/cpu)
#   _ca_disable            set to "1" for total bypass (no dispatch touch, no wait)
#   _ca_window             min seconds between dispatches (empty = no window check)
#   _ca_dispatch           dispatch coordination file path (empty = no coordination)
#   _ca_log_prefix         stderr message prefix (e.g. "verify.sh" or "cpu-admit")
#   _ca_gate_name          gate name for messages (e.g. "PSI gate" / "compile-gate" / "")
#   _ca_failopen_txt       phrase in the fail-open WARNING line (e.g. "PSI gate disabled")
#   _ca_clock_reason       reason token for @@REIFY_CLOCK_*@@ markers (empty = no markers).
#                          When non-empty: emits STOP/HEARTBEAT/START via lib_clock_stop.sh
#                          on any contended wait, in BOTH requeue and admit mode (task 4920 —
#                          admit mode moved INTO clock-stop scope; PRD D2 reversed now that
#                          the seam is deployed, task 4838/dark_factory:1916).  A reason-less
#                          admit call fails open immediately (see BEHAVIOR below) rather than
#                          holding without marker coverage.
#                          Vocabulary: "psi_pressure" (the PSI-gate/compile-gate clock-stop
#                          reason; reused for both cpu_admit modes).
#   _ca_mem_proc_path      memory PSI source (default /proc/pressure/memory)
#   _ca_mem_full_threshold memfull avg10 ceiling (empty = memory dimension OFF)
#   _ca_mem_some_threshold memsome avg10 ceiling (empty = memsome dimension OFF)
#   _ca_exempt             explicit admission exemption: "1" exempts, "0" does not,
#                          whatever DF_VERIFY_ROLE says; empty/unset keeps the role
#                          comparison (C-A3).  Any other value returns 64.
#
# BEHAVIOR (PRD §4.1 C-A1..C-A5):
#   C-A1 work-conserving: pass immediately when avg10 < _ca_threshold.
#   C-A3 merge bypass: DF_VERIFY_ROLE=merge → immediate pass (touches dispatch if set).
#        An explicit _ca_exempt wins over the role; the bypass line names the
#        role the caller runs under.
#   C-A4 fail-open: unreadable _ca_proc_path → pass + warn.
#   C-A5 pressure-reactive only: no fixed-count semaphore (lib_test_semaphore.sh
#        stays scoped to the verify test×test region; _ca_window/_ca_dispatch are
#        optional time-spacing — they do NOT add a fixed cap).
#   admit mode (task 4920): continuous HOLD until PSI drops on any dimension —
#     NO MORE admit-on-timeout.  Requires a non-empty _ca_clock_reason (every
#     production caller sets one); a reason-less call fails open immediately
#     instead of holding blind (no marker coverage) or admitting-on-timeout.
#     NEVER exits 75 — a hold can delay/stagger a compile/agent-cargo start
#     but can never requeue a task (storm-proof).
#   requeue mode: exit-75-on-timeout (EX_TEMPFAIL → orchestrator requeues),
#     unless _ca_max_wait="unlimited" + a clock reason is set (continuous wait).
#
# DIRECT-EXEC KNOBS (CLI / agent path — no window/dispatch; pure pressure-reactive):
#   REIFY_CPU_ADMIT_THRESHOLD          avg10 ceiling (default 50)
#   REIFY_CPU_ADMIT_MAX_WAIT           timeout in seconds (default 300); requeue-mode
#                                       deadline only — admit mode (task 4920) is always
#                                       a continuous hold once a clock reason is set (the
#                                       CLI/agent path always sets one), so this knob is
#                                       inoperative for admit except as the fallback value
#                                       substituted by the reason-less "unlimited" guard
#   REIFY_CPU_ADMIT_POLL               recheck interval in seconds (default 5)
#   REIFY_CPU_ADMIT_PROC_PATH          PSI source (default /proc/pressure/cpu)
#   REIFY_CPU_ADMIT_DISABLE            set to 1 for total bypass (break-glass)
#   REIFY_CPU_ADMIT_MEM_PROC_PATH      memory PSI source (default /proc/pressure/memory)
#   REIFY_CPU_ADMIT_MEM_FULL_THRESHOLD memfull avg10 ceiling (default 10; memory
#                                       dimension default-ON on the CLI/agent axis
#                                       as of task 4911; empty = OFF)
#   REIFY_CPU_ADMIT_MEM_SOME_THRESHOLD memsome avg10 ceiling (default empty = OFF)

# Source guard — prevent double-sourcing.
if [ "${_REIFY_CPU_ADMIT_SH_SOURCED:-}" = "1" ]; then
    return 0 2>/dev/null || true
fi
_REIFY_CPU_ADMIT_SH_SOURCED=1

# Source the shared clock-stop emitter (clock_emit_stop/heartbeat/start).
# CWD-independent via BASH_SOURCE resolution — mirrors lib_slot_acquire.sh's idiom.
# Guarded existence check mirrors verify.sh's lib_test_semaphore.sh sourcing: a
# missing/mislocated lib surfaces a directed error, not a cryptic `source: No such file`.
_ca_clock_lib="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib_clock_stop.sh"
if [ ! -f "$_ca_clock_lib" ]; then
    echo "cpu-admit.sh: required lib not found next to script: $_ca_clock_lib" >&2
    exit 1
fi
source "$_ca_clock_lib"

# ---------------------------------------------------------------------------
# cpu_admit_read_avg10 <proc_path> [line]
# Parse the avg10 value from a /proc/pressure/*-formatted file.
# Optional 2nd arg selects the PSI line to read: "some" (default) or "full".
# The /proc/pressure/cpu and /proc/pressure/memory formats are identical, so
# this function reads either file with either line selector.
# Echoes the numeric avg10 string (e.g. "42.50") on success; echoes the empty
# string on parse failure, missing file, or any awk error.
# Moved verbatim from verify.sh _psi_read_avg10 (renamed for cpu-admit.sh scope).
# The 3 existing 1-arg internal callers are unaffected (2nd arg defaults to "some").
# ---------------------------------------------------------------------------
cpu_admit_read_avg10() {
    local _want="${2:-some}"
    awk -v want="$_want" '$1 == want {
        for (i=2; i<=NF; i++) {
            if ($i ~ /^avg10=/) { v=$i; sub(/^avg10=/, "", v); print v; exit }
        }
    }' "$1" 2>/dev/null || echo ""
}

# ---------------------------------------------------------------------------
# _cpu_admit_psi_should_pass <timestamp>
# Helper for cpu_admit's flock-coordinated path.
# Returns 0 if both PSI and window conditions are satisfied (safe to dispatch),
# or 1 otherwise.  Reads _ca_proc_path, _ca_threshold, _ca_window, _ca_dispatch
# from the calling scope (bash dynamic scoping; locals visible to callees).
# Moved verbatim from verify.sh _psi_should_pass (variable names updated).
# ---------------------------------------------------------------------------
_cpu_admit_psi_should_pass() {
    local _ts="$1" _mtime _age _avg10
    _mtime=$(stat -c %Y "$_ca_dispatch" 2>/dev/null || echo 0)
    _age=$(( _ts - _mtime ))
    _avg10="$(cpu_admit_read_avg10 "$_ca_proc_path")"
    [ -n "$_avg10" ] && \
        awk -v p="$_avg10" -v t="$_ca_threshold" 'BEGIN{exit !(p<t)}' && \
        [ "$_age" -ge "$_ca_window" ]
}

# ---------------------------------------------------------------------------
# _cpu_admit_mem_pressure_high()
# Returns 0 (shell true = back off) when memory pressure exceeds a configured
# threshold.  Returns 1 (shell false = ok/admit) when:
#   - no memory threshold configured (_ca_mem_full_threshold empty) → dimension OFF
#   - memory PSI source unreadable → per-dimension fail-open (never blocks)
#   - memfull avg10 is below the configured threshold
# Reads _ca_mem_proc_path, _ca_mem_full_threshold from the calling scope.
# set -e safe: all branching via if-blocks; no unguarded non-zero exit.
# Callers use: `! _cpu_admit_mem_pressure_high` → true when ok to admit.
# ---------------------------------------------------------------------------
_cpu_admit_mem_pressure_high() {
    # No threshold configured for either dimension → memory gating OFF → ok/admit
    if [ -z "${_ca_mem_full_threshold:-}" ] && [ -z "${_ca_mem_some_threshold:-}" ]; then
        return 1
    fi
    local _path="${_ca_mem_proc_path:-/proc/pressure/memory}"
    # Fail-open: unreadable mem source → ok/admit (per-dimension fail-open)
    if [ ! -r "$_path" ]; then
        return 1
    fi
    # Check memfull threshold (full line) — primary signal
    if [ -n "${_ca_mem_full_threshold:-}" ]; then
        local _memfull
        _memfull="$(cpu_admit_read_avg10 "$_path" full)"
        if [ -n "$_memfull" ] && \
           awk -v p="$_memfull" -v t="$_ca_mem_full_threshold" 'BEGIN{exit !(p>=t)}'; then
            return 0  # back off: memfull avg10 >= threshold
        fi
    fi
    # Check memsome threshold (some line) — optional early-warning dimension
    if [ -n "${_ca_mem_some_threshold:-}" ]; then
        local _memsome
        _memsome="$(cpu_admit_read_avg10 "$_path" some)"
        if [ -n "$_memsome" ] && \
           awk -v p="$_memsome" -v t="$_ca_mem_some_threshold" 'BEGIN{exit !(p>=t)}'; then
            return 0  # back off: memsome avg10 >= threshold
        fi
    fi
    return 1  # ok/admit
}

# ---------------------------------------------------------------------------
# cpu_admit <mode>
# Unified PSI-admission gate.  Caller sets _ca_* variables before calling;
# see CALLER CONTRACT in the header above.
# ---------------------------------------------------------------------------
cpu_admit() {
    local _mode="$1"

    # Validate mode
    case "$_mode" in
        admit|requeue) ;;
        *)
            echo "${_ca_log_prefix:-cpu-admit}: ERROR — unknown mode '${_mode}' (want admit|requeue)" >&2
            return 64
            ;;
    esac

    # Exemption: an explicit _ca_exempt wins; empty/unset leaves it to the role.
    local _exempt
    case "${_ca_exempt:-}" in
        1) _exempt=1 ;;
        0) _exempt=0 ;;
        "")
            if [ "${DF_VERIFY_ROLE:-task}" = "merge" ]; then _exempt=1; else _exempt=0; fi
            ;;
        *)
            echo "${_ca_log_prefix:-cpu-admit}: ERROR — invalid _ca_exempt '${_ca_exempt}' (want 0|1)" >&2
            return 64
            ;;
    esac

    # Clamp POLL to a sane minimum: sleep 0 (or an invalid value) causes a
    # tight busy-spin hammering date + cpu_admit_read_avg10 for up to MAX_WAIT.
    # NOTE: Previously only compile_gate clamped POLL; psi_gate did not.
    # Applying the clamp unconditionally here is a deliberate, beneficial
    # widening — it prevents a busy-spin on the requeue path too (e.g. if
    # REIFY_PSI_GATE_POLL=0/invalid is ever set).  Not a silent divergence.
    local _poll="${_ca_poll:-5}"
    [ "$_poll" -ge 1 ] 2>/dev/null || _poll=1

    # Build a per-message gate tag for consistent prefixing:
    #   non-empty _ca_gate_name → "verify.sh: PSI gate" prefix family
    #   empty _ca_gate_name     → "cpu-admit:" prefix (CLI / agent path)
    local _gate_tag=""
    [ -n "${_ca_gate_name:-}" ] && _gate_tag="${_ca_gate_name} "

    # (1) Break-glass bypass — total bypass: no PSI read, no dispatch touch, no wait.
    if [ "${_ca_disable:-}" = "1" ]; then
        echo "${_ca_log_prefix:-cpu-admit}: ${_gate_tag}disabled" >&2
        return 0
    fi

    # (2) Exempt bypass: skip wait + touch dispatch (if set) so the next task backs off.
    # The DF_VERIFY_ROLE=merge bypass is enforced here; callers (psi_gate/compile_gate)
    # document this delegation with a comment referencing DF_VERIFY_ROLE=merge.
    if [ "$_exempt" = "1" ]; then
        if [ -n "${_ca_dispatch:-}" ]; then
            touch "$_ca_dispatch"
            echo "${_ca_log_prefix:-cpu-admit}: ${_gate_tag}bypass (role=${DF_VERIFY_ROLE:-task}) — timestamp bumped" >&2
        else
            echo "${_ca_log_prefix:-cpu-admit}: ${_gate_tag}bypass (role=${DF_VERIFY_ROLE:-task})" >&2
        fi
        return 0
    fi

    # (3) Fail-open on missing/unreadable PSI source (older kernels / non-Linux).
    # Touch the dispatch file (if set) so cross-process coordination stays consistent.
    if [ ! -r "${_ca_proc_path:-/proc/pressure/cpu}" ]; then
        echo "${_ca_log_prefix:-cpu-admit}: WARNING — ${_ca_failopen_txt:-fail-open} — kernel lacks ${_ca_proc_path:-/proc/pressure/cpu}" >&2
        [ -n "${_ca_dispatch:-}" ] && touch "$_ca_dispatch"
        return 0
    fi

    # (4) Defensive fail-open: a reason-less admit call (task 4920).  Admit mode
    # now HOLDS continuously rather than admitting-on-timeout, and the hold is
    # only observable to dark_factory:1916 via the @@REIFY_CLOCK_*@@ markers —
    # a hold with no _ca_clock_reason would emit NO markers, so the wait span
    # could not be excluded from verify_command_timeout_secs (blind hold ->
    # exit 124 -> BLOCKED, the exact failure this task avoids).  Every
    # production admit caller (compile_gate, the CLI/agent-shim main-guard,
    # cpu-governed-exec's degrade path via the CLI) sets
    # _ca_clock_reason="psi_pressure", so this branch is defensive-only —
    # admit immediately with a warning rather than holding blind.  Never
    # exits 75 here either (admit mode never requeues).
    if [ "$_mode" = "admit" ] && [ -z "${_ca_clock_reason:-}" ]; then
        echo "${_ca_log_prefix:-cpu-admit}: WARNING — admit mode called with no clock-stop reason; admitting immediately (cannot safely hold without marker coverage)" >&2
        return 0
    fi

    # (5) Detect unlimited mode BEFORE the deadline arithmetic so the sentinel
    # "unlimited" (case-insensitive) never corrupts _deadline via integer overflow.
    #   admit:   ALWAYS unlimited once we reach here — the guard above has already
    #            returned for the only case where admit would be bounded (no
    #            reason set).  Task 4920 removed admit-on-timeout entirely; the
    #            numeric/"unlimited" value of _ca_max_wait no longer matters.
    #   requeue: unlimited only when the caller explicitly opts in via
    #            _ca_max_wait="unlimited" (case-insensitive) AND a clock reason
    #            is set — unchanged from the pre-4920 behavior.
    local _ca_unlimited=0
    case "$_mode" in
        admit)
            _ca_unlimited=1
            ;;
        requeue)
            if [ -n "${_ca_clock_reason:-}" ]; then
                case "${_ca_max_wait:-300}" in
                    [Uu][Nn][Ll][Ii][Mm][Ii][Tt][Ee][Dd]) _ca_unlimited=1 ;;
                esac
            fi
            ;;
    esac

    # Guard: if _ca_max_wait is "unlimited" but unlimited mode was NOT activated
    # (requeue mode with an empty _ca_clock_reason — the only remaining case;
    # admit mode is unconditionally unlimited above), the arithmetic below
    # would silently treat "unlimited" as an unset variable (= 0), collapsing
    # _deadline to _ca_start and causing an immediate exit-75 without a real
    # wait.  Warn explicitly and substitute the numeric default so the caller
    # never silently ignores a misconfigured sentinel.
    if [ "$_ca_unlimited" -eq 0 ]; then
        case "${_ca_max_wait:-300}" in
            [Uu][Nn][Ll][Ii][Mm][Ii][Tt][Ee][Dd])
                echo "${_ca_log_prefix:-cpu-admit}: WARNING — 'unlimited' max_wait ignored in $_mode mode (no _ca_clock_reason); falling back to 300s" >&2
                _ca_max_wait=300
                ;;
        esac
    fi

    # (6) Poll loop: wait for admission conditions to be satisfied.
    local _deadline _ca_start
    clock_now_epoch _ca_start
    if [ "$_ca_unlimited" -eq 0 ]; then
        _deadline=$(( _ca_start + ${_ca_max_wait:-300} ))
    else
        _deadline=0   # unused in unlimited mode; set for set -u safety
    fi

    # Clock-stop state: _ca_waited tracks whether we've entered a wait.
    local _ca_waited=0
    local _ca_last_hb=0

    while true; do
        local _now _flock_rc
        clock_now_epoch _now
        _flock_rc=10  # not-yet (default: condition not met)

        if [ -n "${_ca_dispatch:-}" ] && [ -n "${_ca_window:-}" ]; then
            # Flock-coordinated path: WINDOW spacing + dispatch-file touch.
            # (psi_gate mode: window + dispatch ON)
            # The read-mtime / compare / touch critical section is wrapped in a
            # flock so concurrent waiters pass one-at-a-time and each pass
            # re-touches — guaranteeing consecutive passes are >= _ca_window apart.
            # Relocated verbatim from verify.sh psi_gate loop (preserving
            # concurrent-burst atomicity; see test_psi_gate.sh Cycle 2).
            if command -v flock >/dev/null 2>&1; then
                # Atomic check-and-touch inside a flock subshell.
                # Exit codes: 0=pass, 9=lock-timeout, 10=not-yet.
                # The subshell exits immediately so the FD is not inherited by
                # long-lived children (no cargo/sccache FD-9-inheritance hazard).
                _flock_rc=0
                (
                    flock -w 5 9 || exit 9
                    clock_now_epoch _ts
                    if _cpu_admit_psi_should_pass "$_ts" && \
                       ! _cpu_admit_mem_pressure_high; then
                        touch "$_ca_dispatch"
                        exit 0
                    fi
                    exit 10
                ) 9>"${_ca_dispatch}.lock" || _flock_rc=$?
                # ${_ca_dispatch}.lock is a single fixed-name file — one lockfile
                # per coordination point, does not accumulate.
            else
                # lock-free best-effort fallback (flock not available)
                local _ts
                clock_now_epoch _ts
                if _cpu_admit_psi_should_pass "$_ts" && \
                   ! _cpu_admit_mem_pressure_high; then
                    touch "$_ca_dispatch"
                    _flock_rc=0
                fi
            fi
        else
            # Simple pressure-only check (compile_gate mode: no window/dispatch).
            # Admit immediately if: (PSI unreadable/unparseable OR avg10 < threshold)
            # AND memory pressure is not high (_cpu_admit_mem_pressure_high returns 1).
            local _avg10
            _avg10="$(cpu_admit_read_avg10 "${_ca_proc_path:-/proc/pressure/cpu}")"
            if { [ -z "$_avg10" ] || \
                 awk -v p="$_avg10" -v t="${_ca_threshold:-50}" 'BEGIN{exit !(p<t)}'; } && \
               ! _cpu_admit_mem_pressure_high; then
                _flock_rc=0
            fi
        fi

        if [ "$_flock_rc" -eq 0 ]; then
            # Admitted.  Emit START iff we waited (STOP/START balanced).
            # Guard elapsed computation on waited flag to avoid unnecessary
            # work on the uncontended fast path (when _ca_waited==0 the helper
            # is a no-op, so computing elapsed is waste; 0 is a safe sentinel
            # value). clock_now_epoch itself is zero-fork either way.
            local _ca_el=0
            if [ "$_ca_waited" -eq 1 ]; then
                local _ca_now_el
                clock_now_epoch _ca_now_el
                _ca_el=$(( _ca_now_el - _ca_start ))
            fi
            clock_exit_wait "${_ca_clock_reason:-}" "$_ca_waited" "$_ca_el"
            return 0
        fi

        # All checks failed — entering / continuing the wait.

        # Enter/continue the wait; emit STOP on first entry if reason is set.
        clock_enter_wait "${_ca_clock_reason:-}" _ca_waited _ca_last_hb

        # Re-sample now: the flock attempt above may have blocked up to 5s,
        # so the value captured at the top of the loop can be stale.
        clock_now_epoch _now

        # Deadline check (finite mode only — requeue with a numeric max_wait;
        # task 4920 removed the admit-mode branch here since admit is now
        # unconditionally unlimited once a clock reason is set, and a
        # reason-less admit already returned above, so this deadline can only
        # fire for requeue).
        if [ "$_ca_unlimited" -eq 0 ] && [ "$_now" -ge "$_deadline" ]; then
            echo "${_ca_log_prefix:-cpu-admit}: ${_gate_tag}gave up after ${_ca_max_wait:-300}s waiting for CPU headroom" >&2
            # STOP may have been emitted (_ca_waited=1) but START is
            # intentionally NOT emitted — exit-75 implicitly closes the
            # STOP span (see lib_clock_stop.sh FINITE-WAIT TIMEOUT note).
            return 75
        fi

        sleep "$_poll"

        # Heartbeat: throttled emission from INSIDE the poll loop (PRD D4 liveness).
        clock_maybe_heartbeat "${_ca_clock_reason:-}" "$_ca_start" _ca_last_hb
    done
}

# ---------------------------------------------------------------------------
# Main-guard: when executed directly, run the cpu-admit CLI.
# sourceable by verify.sh (source guard skips re-execution) AND directly
# executable as `cpu-admit.sh <mode>` (agent shim β and tests).
# ---------------------------------------------------------------------------
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    set -euo pipefail

    if [ "$#" -eq 0 ]; then
        echo "Usage: $(basename "$0") admit|requeue" >&2
        exit 64
    fi

    # Resolve public REIFY_CPU_ADMIT_* knobs for the direct-exec path.
    # No _ca_window / _ca_dispatch: the CLI path is pure pressure-reactive
    # (C-A1..C-A5; the optional time-spacing is a verify.sh-internal concern).
    # Memory dimension (REIFY_CPU_ADMIT_MEM_*): memfull is default-ON at 10 on
    # this CLI/agent axis (task 4911), matching the verify.sh psi_gate/compile_gate
    # wrappers, which already default their OWN REIFY_PSI_GATE_MEM_FULL_THRESHOLD /
    # REIFY_COMPILE_GATE_MEM_FULL_THRESHOLD to 10. Those wrapper locals are set
    # independently of this default (verify.sh sources cpu-admit.sh, and the
    # source-guard skips this main-guard block entirely), so the verify path is
    # unaffected either way. memsome stays OFF by default (empty — opt-in
    # early-warning). Set REIFY_CPU_ADMIT_MEM_FULL_THRESHOLD="" to disable the
    # memory dimension entirely on this axis.
    _ca_threshold="${REIFY_CPU_ADMIT_THRESHOLD:-50}"
    _ca_max_wait="${REIFY_CPU_ADMIT_MAX_WAIT:-300}"
    _ca_poll="${REIFY_CPU_ADMIT_POLL:-5}"
    _ca_proc_path="${REIFY_CPU_ADMIT_PROC_PATH:-/proc/pressure/cpu}"
    _ca_disable="${REIFY_CPU_ADMIT_DISABLE:-}"
    _ca_window=""
    _ca_dispatch=""
    _ca_log_prefix="cpu-admit"
    _ca_gate_name=""
    _ca_failopen_txt="fail-open"
    # No ambient flag exempts the standalone CLI: only the role decides here.
    _ca_exempt=""
    _ca_mem_proc_path="${REIFY_CPU_ADMIT_MEM_PROC_PATH:-/proc/pressure/memory}"
    # Unset-only operator (no colon) is DELIBERATE: unset -> default-ON at 10;
    # an explicit REIFY_CPU_ADMIT_MEM_FULL_THRESHOLD="" must be preserved as
    # empty (the documented escape hatch, disabling the memory dimension via
    # _cpu_admit_mem_pressure_high's empty-check above) rather than coerced
    # back to 10 by a colon-minus. Do not re-add the colon.
    _ca_mem_full_threshold="${REIFY_CPU_ADMIT_MEM_FULL_THRESHOLD-10}"
    _ca_mem_some_threshold="${REIFY_CPU_ADMIT_MEM_SOME_THRESHOLD:-}"
    # Clock-stop reason: psi_pressure for BOTH requeue (PSI-gate path) and admit
    # (task 4920 — admit mode now HOLDS until PSI drops rather than admitting-
    # on-timeout, reusing the psi_pressure token dark_factory:1916 has
    # recognized since the 2026-06-27 clock-stop deploy, task 4838).  Any other
    # first arg (e.g. a bad mode) gets no reason — cpu_admit validates and
    # returns 64 before the reason is ever consulted.
    case "$1" in
        admit|requeue) _ca_clock_reason="psi_pressure" ;;
        *)             _ca_clock_reason="" ;;
    esac

    cpu_admit "$1"
    exit $?
fi
