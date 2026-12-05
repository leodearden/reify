#!/usr/bin/env bash
# tests/infra/test_cpu_governed_exec.sh — integration tests for
# scripts/cpu-governed-exec.sh (cgroup-v2 cpu.weight placement, task 4632).
#
# Test coverage added incrementally (TDD steps):
#   A: arg-contract (EX_USAGE=64 on bad/missing args)               host-independent
#   B: lib_cgroup.sh detection/resolution                            host-independent (fixture)
#   C: fail-open / degrade execution                                 host-independent (fixture)
#   E: scope lifetime tie (stubbed systemd-run argv, PRD C-G5)       needs /sys/fs/cgroup only
#
# Real governed cgroup-placement assertions (scope, weight, cpu.max, exit
# code — formerly "D" in this file) live in the host-exclusive sibling
# test_cpu_governed_exec_hostexcl.sh (task 4927, H6 split — see
# docs/prds/run-all-host-infra-partition.md §11 decision (b)): they place a
# real systemd-run --user scope under real cgroup delegation, so they were
# extracted to keep this file hermetic/pool-safe under concurrency.
#
# Auto-discovered by tests/infra/run_all.sh (glob test_*.sh).
# No cargo/npm builds — pure shell/cgroup hermetic assertions.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
WRAPPER="$REPO_ROOT/scripts/cpu-governed-exec.sh"
LIB="$REPO_ROOT/scripts/lib_cgroup.sh"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || {
    echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh" >&2
    exit 1
}
# shellcheck source=tests/infra/test_helpers.sh
source "$SCRIPT_DIR/test_helpers.sh"

echo "=== cpu-governed-exec.sh tests (task 4632) ==="

# ---------------------------------------------------------------------------
# Hermetic workdir — cleaned up on exit.
# ---------------------------------------------------------------------------
WORK="$(mktemp -d)"

trap 'rm -rf "$WORK"' EXIT

# Degrade fixture: controllers file that lacks the 'cpu' token (simulates an
# undelegated host), used to force the degrade path deterministically.
echo "memory pids" > "$WORK/controllers_no_cpu"

# Stuck-high CPU PSI fixture (task 4920, C6/C7): avg10 pinned well above the
# default REIFY_CPU_ADMIT_THRESHOLD=50 and never cleared, so cpu-admit.sh's
# admit-mode continuous hold (task 4920) would spin forever on this input if
# nothing bypassed it. Only a "some" line is written — cpu_admit_read_avg10
# defaults to reading the "some" line for the CPU dimension, mirroring the
# real kernel /proc/pressure/cpu (which has no "full" line).
printf 'some avg10=99.00 avg60=99.00 avg300=99.00 total=0\n' > "$WORK/psi_cpu_stuck"

# Quiet memory PSI fixture: memfull avg10=0.00 keeps the default-ON memory
# dimension (task 4911) satisfied, so the stuck CPU fixture above is the sole
# admission blocker in C6/C7.
printf 'some avg10=0.00 avg60=0.00 avg300=0.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n' \
    > "$WORK/psi_mem_quiet"

# ---------------------------------------------------------------------------
# host_supports_governance — gate helper for the host-dependent green path.
# Sources lib_cgroup.sh and calls cgroup_governance_supported with no
# overrides (real detection against the live host).
# Returns 0 if the host can run governed placement, 1 otherwise.
# ---------------------------------------------------------------------------
host_supports_governance() {
    [ -f "$LIB" ] || return 1
    # Source in a subshell to avoid polluting global env.
    (
        # shellcheck source=scripts/lib_cgroup.sh
        source "$LIB"
        cgroup_governance_supported
    )
}

# ---------------------------------------------------------------------------
# A: arg-contract assertions — EX_USAGE=64, host-independent.
# (added in step-1)
# ---------------------------------------------------------------------------
echo ""
echo "--- A: arg-contract (EX_USAGE=64) ---"

# (a) No args at all.
assert "A1: no args → exit 64" \
    bash -c '
        out=$(bash "$1" 2>&1); rc=$?
        [ "$rc" -eq 64 ] && printf "%s\n" "$out" | grep -qi "usage"
    ' _ "$WRAPPER"

# (b) Missing --role entirely (only -- CMD given).
assert "A2: missing --role → exit 64" \
    bash -c '
        out=$(bash "$1" -- true 2>&1); rc=$?
        [ "$rc" -eq 64 ] && printf "%s\n" "$out" | grep -qi "usage"
    ' _ "$WRAPPER"

# (c) Invalid role value.
assert "A3: --role bogus → exit 64" \
    bash -c '
        out=$(bash "$1" --role bogus -- true 2>&1); rc=$?
        [ "$rc" -eq 64 ] && printf "%s\n" "$out" | grep -qi "usage"
    ' _ "$WRAPPER"

# (d) Missing -- separator (role given but no separator).
assert "A4: missing -- separator → exit 64" \
    bash -c '
        out=$(bash "$1" --role task true 2>&1); rc=$?
        [ "$rc" -eq 64 ] && printf "%s\n" "$out" | grep -qi "usage"
    ' _ "$WRAPPER"

# (e) --role given and -- present but no command after --.
assert "A5: --role task -- (no cmd) → exit 64" \
    bash -c '
        out=$(bash "$1" --role task -- 2>&1); rc=$?
        [ "$rc" -eq 64 ] && printf "%s\n" "$out" | grep -qi "usage"
    ' _ "$WRAPPER"

# ---------------------------------------------------------------------------
# B: lib_cgroup.sh detection/resolution assertions.
# (added in step-3)
# ---------------------------------------------------------------------------
echo ""
echo "--- B: lib_cgroup.sh detection/resolution ---"

# B1: cgroup_role_weight defaults.
assert "B1a: cgroup_role_weight task == 100 (default)" \
    bash -c '
        source "$1"
        w=$(cgroup_role_weight task)
        [ "$w" = "100" ]
    ' _ "$LIB"

assert "B1b: cgroup_role_weight merge == 300 (default)" \
    bash -c '
        source "$1"
        w=$(cgroup_role_weight merge)
        [ "$w" = "300" ]
    ' _ "$LIB"

# B2: weight env overrides.
assert "B2a: REIFY_CPU_GOVERN_W_TASK=250 overrides task weight" \
    bash -c '
        source "$1"
        w=$(REIFY_CPU_GOVERN_W_TASK=250 cgroup_role_weight task)
        [ "$w" = "250" ]
    ' _ "$LIB"

assert "B2b: REIFY_CPU_GOVERN_W_MERGE=400 overrides merge weight" \
    bash -c '
        source "$1"
        w=$(REIFY_CPU_GOVERN_W_MERGE=400 cgroup_role_weight merge)
        [ "$w" = "400" ]
    ' _ "$LIB"

# B3: non-integer weight rejected with non-zero exit.
assert "B3: non-integer REIFY_CPU_GOVERN_W_TASK rejected (non-zero)" \
    bash -c '
        source "$1"
        ! (REIFY_CPU_GOVERN_W_TASK=abc cgroup_role_weight task 2>/dev/null)
    ' _ "$LIB"

# B4: cgroup_role_slice defaults.
assert "B4a: cgroup_role_slice task == df-reify-governed-agents.slice" \
    bash -c '
        source "$1"
        unset REIFY_CPU_GOVERN_SLICE_TASK REIFY_CPU_GOVERN_SLICE_MERGE
        s=$(cgroup_role_slice task)
        echo "resolved task slice: $s"
        [ "$s" = "df-reify-governed-agents.slice" ]
    ' _ "$LIB"

assert "B4b: cgroup_role_slice merge == df-reify-governed-merge.slice" \
    bash -c '
        source "$1"
        unset REIFY_CPU_GOVERN_SLICE_TASK REIFY_CPU_GOVERN_SLICE_MERGE
        s=$(cgroup_role_slice merge)
        echo "resolved merge slice: $s"
        [ "$s" = "df-reify-governed-merge.slice" ]
    ' _ "$LIB"

# B4c: systemd nests a slice under the name with its last dash-segment
# stripped (a dash-free name sits under the root -.slice). Both default role
# slices must be siblings of one parent (C-G2), and that parent must sit under
# the project slice df-reify.slice, under df.slice (task 9998). The parent's
# own name is B4a/B4b's to pin, not this row's.
assert "B4c: default role slices are siblings (C-G2) whose parent nests under df-reify.slice then df.slice" \
    bash -c '
        source "$1"
        unset REIFY_CPU_GOVERN_SLICE_TASK REIFY_CPU_GOVERN_SLICE_MERGE
        slice_parent() {
            local stem="${1%.slice}"
            case "$stem" in
                *-*) echo "${stem%-*}.slice" ;;
                *)   echo "-.slice" ;;
            esac
        }
        task=$(cgroup_role_slice task)
        merge=$(cgroup_role_slice merge)
        task_parent=$(slice_parent "$task")
        merge_parent=$(slice_parent "$merge")
        project=$(slice_parent "$task_parent")
        top=$(slice_parent "$project")
        echo "task=$task -> $task_parent; merge=$merge -> $merge_parent"
        echo "$task_parent -> $project -> $top"
        [ "$task_parent" = "$merge_parent" ] &&
            [ "$project" = "df-reify.slice" ] &&
            [ "$top" = "df.slice" ]
    ' _ "$LIB"

# B5: slice env overrides.
assert "B5a: REIFY_CPU_GOVERN_SLICE_TASK override honored" \
    bash -c '
        source "$1"
        s=$(REIFY_CPU_GOVERN_SLICE_TASK=custom-task.slice cgroup_role_slice task)
        [ "$s" = "custom-task.slice" ]
    ' _ "$LIB"

assert "B5b: REIFY_CPU_GOVERN_SLICE_MERGE override honored" \
    bash -c '
        source "$1"
        s=$(REIFY_CPU_GOVERN_SLICE_MERGE=custom-merge.slice cgroup_role_slice merge)
        [ "$s" = "custom-merge.slice" ]
    ' _ "$LIB"

# B6: cgroup_governance_supported returns non-zero when DISABLE=1.
assert "B6: REIFY_CPU_GOVERN_DISABLE=1 → governance unsupported (non-zero)" \
    bash -c '
        source "$1"
        ! (REIFY_CPU_GOVERN_DISABLE=1 cgroup_governance_supported 2>/dev/null)
    ' _ "$LIB"

# B7: cgroup_governance_supported returns non-zero when controllers file has no cpu.
assert "B7: no-cpu controllers fixture → governance unsupported" \
    bash -c '
        source "$1"
        ! (REIFY_CPU_GOVERN_CONTROLLERS_PATH="$2" cgroup_governance_supported 2>/dev/null)
    ' _ "$LIB" "$WORK/controllers_no_cpu"

# B8: (host-gated) governance supported on the real delegated host.
if host_supports_governance; then
    assert "B8: real host → cgroup_governance_supported returns 0" \
        bash -c '
            source "$1"
            cgroup_governance_supported
        ' _ "$LIB"
else
    echo "  SKIP B8: host does not support cgroup governance (fail-open host)"
fi

# B9: the scope lifetime tie's owner lookup (task 5908, PRD C-G5).
# cgroup_owning_service maps a cgroup path to the first unit below
# user@<uid>.service (slices skipped) when that unit is a *.service, or to
# nothing; it returns 0 in every case.
B9_USER_MGR="/user.slice/user-1000.slice/user@1000.service"
b9_owner_row() {
    local label="$1" path="$2" want="$3"
    assert "$label" \
        bash -c '
            source "$1"
            got=$(cgroup_owning_service "$2"); rc=$?
            echo "path=[$2] got=[$got] want=[$3] rc=$rc"
            [ "$rc" -eq 0 ] && [ "$got" = "$3" ]
        ' _ "$LIB" "$path" "$want"
}
b9_owner_row "B9a: owner of the agent spawn path (DelegateSubgroup=daemon) is the orchestrator service" \
    "$B9_USER_MGR/df.slice/df-reify.slice/orchestrator-reify.service/daemon" \
    "orchestrator-reify.service"
b9_owner_row "B9b: owner of the orchestrator service's own cgroup is that service" \
    "$B9_USER_MGR/df.slice/df-reify.slice/orchestrator-reify.service" \
    "orchestrator-reify.service"
b9_owner_row "B9c: a merge-verify df-verify scope has no owning service" \
    "$B9_USER_MGR/df.slice/df-reify.slice/df-verify-reify-merge-abc.scope" \
    ""
b9_owner_row "B9d: an interactive terminal scope has no owning service" \
    "$B9_USER_MGR/app.slice/app-org.gnome.Terminal.slice/vte-spawn-1.scope" \
    ""
b9_owner_row "B9e: an ssh session scope (no user manager in the path) has no owning service" \
    "/user.slice/user-1000.slice/session-3.scope" \
    ""
b9_owner_row "B9f: a system-manager service has no owning user service" \
    "/system.slice/foo.service" \
    ""
b9_owner_row "B9g: the user manager's init.scope has no owning service" \
    "$B9_USER_MGR/init.scope" \
    ""
b9_owner_row "B9h: the empty path has no owning service (exit 0)" \
    "" \
    ""
b9_owner_row "B9l: a *.service inside a service's delegated subtree is not the owner" \
    "$B9_USER_MGR/df.slice/df-reify.slice/orchestrator-x.service/daemon/sub.service" \
    "orchestrator-x.service"
b9_owner_row "B9m: a *.service inside a scope's subtree makes no owner" \
    "$B9_USER_MGR/app.slice/foo.scope/bar.service" \
    ""

# cgroup_self_path reads the 0:: line of REIFY_CPU_GOVERN_PROC_CGROUP_PATH
# (a read-redirect seam, default /proc/self/cgroup).
printf '0::/a/b.service/daemon\n' > "$WORK/proc_cgroup_unified"
printf '1:name=systemd:/x\n0::/y\n' > "$WORK/proc_cgroup_hybrid"
assert "B9i: cgroup_self_path echoes the 0:: path of the redirected file" \
    bash -c '
        source "$1"
        got=$(REIFY_CPU_GOVERN_PROC_CGROUP_PATH="$2" cgroup_self_path)
        echo "got=[$got]"
        [ "$got" = "/a/b.service/daemon" ]
    ' _ "$LIB" "$WORK/proc_cgroup_unified"
assert "B9j: cgroup_self_path skips a hybrid-layout v1 line before 0::" \
    bash -c '
        source "$1"
        got=$(REIFY_CPU_GOVERN_PROC_CGROUP_PATH="$2" cgroup_self_path)
        echo "got=[$got]"
        [ "$got" = "/y" ]
    ' _ "$LIB" "$WORK/proc_cgroup_hybrid"
assert "B9k: cgroup_self_path with the knob unset reads /proc/self/cgroup" \
    bash -c '
        source "$1"
        unset REIFY_CPU_GOVERN_PROC_CGROUP_PATH
        got=$(cgroup_self_path)
        want=$(sed -n "s/^0:://p" /proc/self/cgroup)
        echo "got=[$got] want=[$want]"
        [ "$got" = "$want" ]
    ' _ "$LIB"

# ---------------------------------------------------------------------------
# C: fail-open / degrade assertions — host-independent.
# (added in step-5)
# ---------------------------------------------------------------------------
echo ""
echo "--- C: fail-open / degrade (host-independent) ---"

# NOTE (task 4920 prerequisite): all C-section invocations below force
# cpu-governed-exec.sh's degrade/fail-open path, which best-effort chains
# `cpu-admit.sh admit || true` against the REAL /proc/pressure/cpu (no
# PROC_PATH fixture available at this layer). cpu-admit.sh's admit mode now
# HOLDS until PSI drops rather than admitting-on-timeout (task 4920), so on a
# PSI-loaded host these tests would hold-then-hang instead of execing fast.
# REIFY_CPU_ADMIT_DISABLE=1 forces cpu-admit.sh's own total-bypass branch
# (immediate return 0), keeping these assertions about the exec/degrade
# contract — not the admit chain — hermetic to host load. No behavior
# assertion changes.

# C1: DISABLE=1 → command executes (SENTINEL in stdout), warning on stderr.
assert "C1: REIFY_CPU_GOVERN_DISABLE=1 → execs command (fail-open)" \
    bash -c '
        out=$(REIFY_CPU_GOVERN_DISABLE=1 REIFY_CPU_ADMIT_DISABLE=1 bash "$1" --role task -- bash -c "echo SENTINEL" 2>/dev/null)
        printf "%s\n" "$out" | grep -q "SENTINEL"
    ' _ "$WRAPPER"

assert "C2: REIFY_CPU_GOVERN_DISABLE=1 → emits degrade/bypass warning to stderr" \
    bash -c '
        err=$(REIFY_CPU_GOVERN_DISABLE=1 REIFY_CPU_ADMIT_DISABLE=1 bash "$1" --role task -- bash -c "echo SENTINEL" 2>&1 >/dev/null)
        printf "%s\n" "$err" | grep -qiE "(degrad|bypass|warn)"
    ' _ "$WRAPPER"

assert "C3: REIFY_CPU_GOVERN_DISABLE=1 → exits 0" \
    bash -c '
        REIFY_CPU_GOVERN_DISABLE=1 REIFY_CPU_ADMIT_DISABLE=1 bash "$1" --role task -- bash -c "echo SENTINEL" >/dev/null 2>&1
    ' _ "$WRAPPER"

# C4: controllers-fixture absent cpu → fail-open exec.
assert "C4: no-cpu controllers fixture → execs command (fail-open)" \
    bash -c '
        out=$(REIFY_CPU_ADMIT_DISABLE=1 REIFY_CPU_GOVERN_CONTROLLERS_PATH="$2" bash "$1" --role task -- bash -c "echo SENTINEL" 2>/dev/null)
        printf "%s\n" "$out" | grep -q "SENTINEL"
    ' _ "$WRAPPER" "$WORK/controllers_no_cpu"

# C5: exit-code preservation through degrade path.
assert "C5: degrade path propagates exit 7" \
    bash -c '
        REIFY_CPU_GOVERN_DISABLE=1 REIFY_CPU_ADMIT_DISABLE=1 bash "$1" --role task -- bash -c "exit 7" >/dev/null 2>&1
        rc=$?
        [ "$rc" -eq 7 ]
    ' _ "$WRAPPER"

# C6/C7 (task 4920 reviewer finding): the degrade path's spawn-time admit call
# (cpu-governed-exec.sh:101, bare `cpu-admit.sh admit || true`) must NEVER
# BLOCK, even under sustained PSI and even when the CALLER sets no
# REIFY_CPU_ADMIT_DISABLE of its own — unlike C1-C5 above, which force
# hermeticity via a caller-side REIFY_CPU_ADMIT_DISABLE=1, these two drive a
# stuck-high CPU PSI fixture straight at the child admit (REIFY_CPU_ADMIT_*
# env is inherited across the wrapper's subprocess call) so the non-blocking
# guarantee is proven to live INSIDE the wrapper itself. `|| true` only
# catches a nonzero exit, not a hang, so this is not redundant with C1-C5.
# `timeout 8` bounds the assertion; a real hold (task 4920 admit mode with no
# bypass) would still be blocking well past 8s, so `rc -ne 124` is a true
# discriminator, not a flaky margin.

# C6: degrade triggered via REIFY_CPU_GOVERN_DISABLE=1 (mirrors C1-C3).
assert "C6: sustained CPU PSI + GOVERN_DISABLE degrade, no caller ADMIT_DISABLE → never blocks" \
    bash -c '
        out=$(REIFY_CPU_GOVERN_DISABLE=1 \
              REIFY_CPU_ADMIT_PROC_PATH="$2" \
              REIFY_CPU_ADMIT_MEM_PROC_PATH="$3" \
              REIFY_CPU_ADMIT_POLL=1 \
              timeout 8 bash "$1" --role task -- bash -c "echo SENTINEL" 2>/dev/null)
        rc=$?
        [ "$rc" -ne 124 ] && printf "%s\n" "$out" | grep -q "SENTINEL"
    ' _ "$WRAPPER" "$WORK/psi_cpu_stuck" "$WORK/psi_mem_quiet"

# C7: degrade triggered via the no-cpu controllers fixture (mirrors C4) —
# proves the non-blocking guarantee is degrade-trigger-independent.
assert "C7: sustained CPU PSI + no-cpu-controllers degrade, no caller ADMIT_DISABLE → never blocks" \
    bash -c '
        out=$(REIFY_CPU_GOVERN_CONTROLLERS_PATH="$2" \
              REIFY_CPU_ADMIT_PROC_PATH="$3" \
              REIFY_CPU_ADMIT_MEM_PROC_PATH="$4" \
              REIFY_CPU_ADMIT_POLL=1 \
              timeout 8 bash "$1" --role task -- bash -c "echo SENTINEL" 2>/dev/null)
        rc=$?
        [ "$rc" -ne 124 ] && printf "%s\n" "$out" | grep -q "SENTINEL"
    ' _ "$WRAPPER" "$WORK/controllers_no_cpu" "$WORK/psi_cpu_stuck" "$WORK/psi_mem_quiet"

# ---------------------------------------------------------------------------
# E: scope lifetime tie (stubbed systemd-run) — task 5908, PRD C-G5.
# The wrapper binds its scope (BindsTo=) to the user service its caller runs
# in. These rows pin the argv it hands systemd-run, through PATH stubs and the
# two read-redirect seams; the live behaviour is section F of the sibling
# test_cpu_governed_exec_hostexcl.sh.
# ---------------------------------------------------------------------------
echo ""
echo "--- E: scope lifetime tie (stubbed systemd-run) ---"

# cgroup_governance_supported's one prerequisite no seam can redirect.
if [ ! -f /sys/fs/cgroup/cgroup.controllers ]; then
    echo "  SKIP E: no cgroup-v2 unified hierarchy (/sys/fs/cgroup/cgroup.controllers absent)"
else
    E_STUB="$WORK/e_stub_bin"
    E_STUB_REFUSE="$WORK/e_stub_refuse_bin"
    mkdir -p "$E_STUB" "$E_STUB_REFUSE"

    # systemctl: a no-op, so cgroup_set_slice_weight touches no real unit.
    printf '#!/usr/bin/env bash\nexit 0\n' > "$E_STUB/systemctl"
    cp "$E_STUB/systemctl" "$E_STUB_REFUSE/systemctl"

    # systemd-run: log the argv as one line of space-delimited %q words (a
    # leading and a trailing space, so a whole-word match is a plain substring
    # match), then exec everything after the first `--`.
    cat > "$E_STUB/systemd-run" <<'STUB'
#!/usr/bin/env bash
{ printf ' %q' "$@"; printf ' \n'; } >> "$E_SYSTEMD_RUN_LOG"
while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do shift; done
shift
exec "$@"
STUB

    # Refusing variant: a tied `true` probe is refused without exec'ing, as
    # systemd refuses a BindsTo= scope whose owner has a stop job queued
    # ("Transaction ... is destructive", observed live 2026-12-05).
    cat > "$E_STUB_REFUSE/systemd-run" <<'STUB'
#!/usr/bin/env bash
{ printf ' %q' "$@"; printf ' \n'; } >> "$E_SYSTEMD_RUN_LOG"
tied=0
for word in "$@"; do
    case "$word" in BindsTo=*) tied=1 ;; esac
done
while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do shift; done
shift
if [ "$tied" = 1 ] && [ "$*" = "true" ]; then
    echo "Failed to start transient scope unit: Transaction for stub.scope/start is destructive" >&2
    exit 1
fi
exec "$@"
STUB
    chmod +x "$E_STUB/systemctl" "$E_STUB/systemd-run" \
        "$E_STUB_REFUSE/systemctl" "$E_STUB_REFUSE/systemd-run"

    echo "cpu memory pids" > "$WORK/controllers_cpu"
    E_OWNED_CGROUP="/user.slice/user-1000.slice/user@1000.service/df.slice/df-x.slice/orchestrator-x.service/daemon"
    E_UNOWNED_CGROUP="/user.slice/user-1000.slice/user@1000.service/df.slice/df-x.slice/df-verify-x-merge-1.scope"
    printf '0::%s\n' "$E_OWNED_CGROUP" > "$WORK/e_cgroup_owned"
    printf '0::%s\n' "$E_UNOWNED_CGROUP" > "$WORK/e_cgroup_unowned"

    # e_run <name> <stub-dir> <proc-cgroup-fixture>
    #   Runs the wrapper once; leaves $WORK/<name>.{log,out,err,rc}.
    e_run() {
        local name="$1" stub="$2" proc_cgroup="$3" rc=0
        : > "$WORK/$name.log"
        env -u REIFY_CPU_GOVERN_DISABLE \
            PATH="$stub:$PATH" \
            E_SYSTEMD_RUN_LOG="$WORK/$name.log" \
            REIFY_CPU_GOVERN_CONTROLLERS_PATH="$WORK/controllers_cpu" \
            REIFY_CPU_GOVERN_PROC_CGROUP_PATH="$proc_cgroup" \
            REIFY_CPU_GOVERN_SLICE_TASK=reify-e-fake.slice \
            bash "$WRAPPER" --role task -- bash -c 'echo SENTINEL; exit 7' \
            > "$WORK/$name.out" 2> "$WORK/$name.err" || rc=$?
        echo "$rc" > "$WORK/$name.rc"
    }

    # E1: an owned caller ties BOTH the `true` probe and the placement.
    e_run e1 "$E_STUB" "$WORK/e_cgroup_owned"
    assert "E1: owned caller → probe and placement both carry -p BindsTo=orchestrator-x.service" \
        bash -c '
            cat "$1"
            [ "$(wc -l < "$1")" -eq 2 ] &&
                [ "$(grep -cF -- " -p BindsTo=orchestrator-x.service " "$1")" -eq 2 ] &&
                sed -n 1p "$1" | grep -qE " -- true $" &&
                grep -qx SENTINEL "$2"
        ' _ "$WORK/e1.log" "$WORK/e1.out"

    # E2: a caller with no owning user service (merge verify) stays untied.
    e_run e2 "$E_STUB" "$WORK/e_cgroup_unowned"
    assert "E2: unowned caller (df-verify scope) → no BindsTo, CMD runs, exit 7" \
        bash -c '
            cat "$1"
            [ "$(wc -l < "$1")" -eq 2 ] &&
                ! grep -qF BindsTo "$1" &&
                grep -qx SENTINEL "$2" &&
                [ "$(cat "$3")" -eq 7 ]
        ' _ "$WORK/e2.log" "$WORK/e2.out" "$WORK/e2.rc"

    # E3: systemd refuses the tied probe → the existing fail-open path runs CMD
    # in the caller's own cgroup. No untied placement: a retry without the tie
    # would reopen prerequisite (b), a scope that outlives its owner.
    e_run e3 "$E_STUB_REFUSE" "$WORK/e_cgroup_owned"
    assert "E3: refused tied probe → fail-open (SENTINEL, exit 7, warning), no untied placement" \
        bash -c '
            cat "$1"; cat "$3"
            [ "$(wc -l < "$1")" -eq 1 ] &&
                grep -qF -- " -p BindsTo=orchestrator-x.service " "$1" &&
                grep -qE " -- true $" "$1" &&
                grep -qx SENTINEL "$2" &&
                grep -qF "degrading (fail-open)" "$3" &&
                [ "$(cat "$4")" -eq 7 ]
        ' _ "$WORK/e3.log" "$WORK/e3.out" "$WORK/e3.err" "$WORK/e3.rc"
fi

test_summary
