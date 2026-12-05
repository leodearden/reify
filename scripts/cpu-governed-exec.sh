#!/usr/bin/env bash
# scripts/cpu-governed-exec.sh — cgroup-v2 cpu.weight placement wrapper (task 4632).
#
# Usage:
#   cpu-governed-exec.sh --role <task|merge> -- CMD [ARGS...]
#
# Places CMD's process tree in a cgroup-v2 scope under the appropriate role
# slice with cpu.weight set by role, so under contention the kernel shares CPU
# time by weight while a lone scope absorbs the whole box (work-conserving).
# lib_cgroup.sh::cgroup_role_slice resolves each role's slice and documents
# the defaults.
#
# Fails-open (C-G4): when cgroup governance is unsupported or force-disabled,
# emits a warning and execs CMD directly (with nice de-prioritization if
# available). Never blocks.
#
# Lifetime (C-G5): the scope is bound (BindsTo=) to the user service the
# caller runs in, so it stops whenever that service stops, restarts or
# crashes. A caller with no owning user service gets an untied scope. Contract:
# docs/prds/cpu-load-admission-control.md C-G5.
#
# Knobs:
#   REIFY_CPU_GOVERN_DISABLE       set to 1 to force the degrade/fail-open path
#   REIFY_CPU_GOVERN_W_TASK        task role cpu.weight override (default 100)
#   REIFY_CPU_GOVERN_W_MERGE       merge role cpu.weight override (default 300)
#   REIFY_CPU_GOVERN_SLICE_TASK    task role slice override
#   REIFY_CPU_GOVERN_SLICE_MERGE   merge role slice override
#   REIFY_CPU_GOVERN_NICE          nice level for fail-open path (default 10)
#   REIFY_CPU_GOVERN_CONTROLLERS_PATH  override for delegation detection (test seam)
#   REIFY_CPU_GOVERN_PROC_CGROUP_PATH  override for the caller's /proc/self/cgroup (test seam)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# ---------------------------------------------------------------------------
# usage — print usage to stderr and exit 64 (EX_USAGE).
# ---------------------------------------------------------------------------
usage() {
    echo "Usage: $(basename "$0") --role <task|merge> -- CMD [ARGS...]" >&2
    echo "  --role <task|merge>   CPU scheduling role (required)" >&2
    echo "  --                    separator; CMD and its args follow" >&2
    exit 64
}

# ---------------------------------------------------------------------------
# Argument parsing.
# ---------------------------------------------------------------------------
role=""
separator_seen=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --role)
            shift
            if [ "$#" -eq 0 ]; then
                usage
            fi
            role="$1"
            shift
            ;;
        --)
            separator_seen=1
            shift
            break
            ;;
        *)
            usage
            ;;
    esac
done

# Validate: role must be present and valid.
if [ -z "$role" ]; then
    usage
fi
case "$role" in
    task|merge) ;;
    *) usage ;;
esac

# Validate: -- separator must have been seen.
if [ "$separator_seen" -eq 0 ]; then
    usage
fi

# Validate: at least one CMD token must follow --.
if [ "$#" -eq 0 ]; then
    usage
fi

# ---------------------------------------------------------------------------
# Source lib_cgroup.sh for detection and weight/slice resolution.
# ---------------------------------------------------------------------------
LIB="$SCRIPT_DIR/lib_cgroup.sh"
# shellcheck source=scripts/lib_cgroup.sh
source "$LIB"

# ---------------------------------------------------------------------------
# Check if governance is supported; degrade (fail-open) if not.
# ---------------------------------------------------------------------------
if ! cgroup_governance_supported; then
    echo "WARNING — cgroup governance unavailable, degrading (fail-open): role=$role cmd=$1" >&2

    # Best-effort: chain cpu-admit.sh admit (task α — shared PSI-admission core,
    # now landed) if present and executable; the [ -x ] guard keeps it a no-op
    # on hosts without it. REIFY_CPU_ADMIT_DISABLE=1 is prefix-scoped to ONLY
    # this spawn-time call (NOT exported) — task 4920 made admit mode an
    # unconditional continuous hold once a clock-stop reason is set (which the
    # CLI main-guard always sets), so an un-bypassed call here would hold
    # forever under sustained PSI, breaking this wrapper's documented "Never
    # blocks" fail-open contract (agent-SPAWN path; see header above; CLAUDE.md
    # Agent-spawn CPU axis item 1; docs/prds/cpu-load-admission-control.md
    # C-G4 / scenario row 8). The bypass must NOT leak into the `exec nice ...
    # "$@"` below: the spawned agent's own inner-loop agent-bin/cargo ->
    # cpu-admit.sh admit calls retain their intended axis-2 PSI gating, which
    # SHOULD hold under pressure. NOTE this degrade path applies ZERO
    # spawn-time PSI backpressure (the bypass above is a total disable, not a
    # bounded check) — and there is no cgroup weight here either, since
    # reaching this branch means cgroup governance was already found
    # unsupported. The only real backpressure left on THIS path is `nice`
    # plus that per-cargo inner-loop shim, which covers cargo heavy-
    # subcommands only, and only when its dir precedes the real cargo on
    # PATH; other spawned work gets `nice` alone.
    if [ -x "$SCRIPT_DIR/cpu-admit.sh" ]; then
        REIFY_CPU_ADMIT_DISABLE=1 "$SCRIPT_DIR/cpu-admit.sh" admit || true
    fi

    # Best-effort: prepend nice if on PATH.
    nice_level="${REIFY_CPU_GOVERN_NICE:-10}"
    if command -v nice >/dev/null 2>&1; then
        exec nice -n "$nice_level" "$@"
    else
        exec "$@"
    fi
fi

# ---------------------------------------------------------------------------
# Governed path: resolve weight + slice, set slice weight, exec via systemd-run.
# ---------------------------------------------------------------------------
weight="$(cgroup_role_weight "$role")"
slice="$(cgroup_role_slice "$role")"

# Bind the scope to the caller's owning user service (C-G5). Empty owner: no
# tie, as for a df-verify scope, an ssh session or a terminal.
owner="$(cgroup_owning_service "$(cgroup_self_path)")"
tie=()
if [ -n "$owner" ]; then
    tie=(-p "BindsTo=$owner")
fi

# Best-effort: set the slice's cpu.weight so siblings share proportionally.
cgroup_set_slice_weight "$slice" "$weight" || true

# Verify scope creation works at runtime before execing CMD.  Passing
# cgroup_governance_supported does not guarantee a scope can actually be
# created: the DBus session bus may be absent in headless/cron contexts, or a
# transient unit quota may be exceeded.  A trivial probe scope (true) catches
# these launch failures and distinguishes them from CMD's own non-zero exit,
# so we can fall back cleanly (C-G4) without re-running CMD or losing its exit
# code (which `systemd-run ... || exec "$@"` would do).  The probe carries the
# same tie as the placement, so it also catches systemd refusing the tie
# because the owner is already stopping.  That refusal falls through to the
# fail-open branch, which leaves CMD inside the owner's own cgroup: never retry
# untied, which would place a scope that outlives its owner.
if ! systemd-run --user --scope --quiet \
    --slice="$slice" -p CPUWeight="$weight" "${tie[@]}" -- true 2>/dev/null; then
    echo "WARNING — cgroup scope creation failed at runtime, degrading (fail-open): role=$role cmd=$1" >&2
    nice_level="${REIFY_CPU_GOVERN_NICE:-10}"
    if command -v nice >/dev/null 2>&1; then
        exec nice -n "$nice_level" "$@"
    else
        exec "$@"
    fi
fi

# Place the command in a transient scope under the role slice.
# NEVER pass CPUQuota — keeps cpu.max=max (work-conserving, C-G1).
exec systemd-run --user --scope --quiet \
    --slice="$slice" \
    -p CPUWeight="$weight" \
    "${tie[@]}" \
    -- "$@"
