#!/usr/bin/env bash
# tests/infra/grep_stub_fixture_lib.sh — a PATH-stub grep that fails on demand.
#
# STUB CONTRACT. `grep_stub_install <dir>` writes an executable <dir>/grep.
# With <dir> first on PATH, a call fails when GREP_STUB_FAIL_ON is non-empty
# and any one argument contains it as a plain substring: the stub prints
# `grep-stub: forced exit <rc>` to stderr and exits ${GREP_STUB_RC:-2}. Every
# other call execs the real grep with its arguments unchanged. Both variables
# are read per call, so a caller picks the failing grep per invocation.
#
# FAIL-ONCE. With GREP_STUB_ONCE_FILE set as well, only the FIRST matching call
# fails: it creates that file (exclusively, so two racing calls cannot both
# fail), and every later matching call, finding the file there, execs the real
# grep. The file left behind shows the stub fired. That lets a caller fail one
# early grep and have the identical greps after it answer truthfully.
#
# Consumers: tests/infra/test_lib_task_citation.sh,
# tests/infra/test_warm_lane_degenerate_ref.sh and
# tests/infra/test_task_branch_contamination_sweep.sh.
#
# Not test_*-named, so run_all.sh does not discover it as a member.
#
# Usage:
#   [ -f "$SCRIPT_DIR/grep_stub_fixture_lib.sh" ] || { echo "ERROR: grep_stub_fixture_lib.sh not found at $SCRIPT_DIR/grep_stub_fixture_lib.sh"; exit 1; }
#   source "$SCRIPT_DIR/grep_stub_fixture_lib.sh"
#   grep_stub_install "$stub_dir"
#   PATH="$stub_dir:$PATH" GREP_STUB_FAIL_ON='^Merge ' bash "$SCRIPT" ...

# Source guard — prevent double-sourcing.
if [ "${_REIFY_GREP_STUB_FIXTURE_LIB_SH_SOURCED:-}" = "1" ]; then
    return 0 2>/dev/null || true
fi
_REIFY_GREP_STUB_FIXTURE_LIB_SH_SOURCED=1

# grep_stub_install <dir>: write the stub as <dir>/grep. The real grep's
# absolute path is resolved here, once, and baked into the stub: a stub that
# searched PATH at run time would find itself. `type -P` also skips any shell
# function named grep.
grep_stub_install() {
    local dir=$1 real
    real="$(type -P grep)" || {
        echo "grep_stub_install: no grep executable on PATH" >&2
        return 1
    }
    {
        printf '#!/usr/bin/env bash\n'
        printf 'real_grep=%q\n' "$real"
        cat <<'STUB'
if [ -n "${GREP_STUB_FAIL_ON:-}" ]; then
    for arg in "$@"; do
        case "$arg" in
            *"$GREP_STUB_FAIL_ON"*)
                if [ -n "${GREP_STUB_ONCE_FILE:-}" ]; then
                    ( set -o noclobber; : >"$GREP_STUB_ONCE_FILE" ) 2>/dev/null || break
                fi
                rc="${GREP_STUB_RC:-2}"
                printf 'grep-stub: forced exit %s\n' "$rc" >&2
                exit "$rc"
                ;;
        esac
    done
fi
exec "$real_grep" "$@"
STUB
    } >"$dir/grep" || return 1
    chmod +x "$dir/grep"
}
