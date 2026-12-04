#!/usr/bin/env bash
# scripts/reify-audit-reinstall.sh — install reify-audit from committed main
# whenever the installed binary's build record says its source changed.
#
# hooks/reference-transaction launches this as a systemd --user transient unit
# each time refs/heads/main moves; an operator may also run it by hand from the
# main checkout. Idempotent: a binary whose record is current at main is left
# alone, so a baseline-only landing costs one `git diff`. The build runs in a
# dedicated shared clone at committed main, never in the main checkout's WIP.
#
# Usage: scripts/reify-audit-reinstall.sh [--no-escalate] [--help]
#   --no-escalate  report a failure on stderr only; file no escalation
#
# Environment:
#   REIFY_AUDIT_BIN             the installed binary (default ~/.cargo/bin/reify-audit)
#   REIFY_AUDIT_REINSTALL_HOME  work dir holding the build checkout, build log,
#                               lock and escalation dedupe state (default
#                               ${XDG_CACHE_HOME:-~/.cache}/reify-audit-install)
#   REIFY_AUDIT_REINSTALL_NICE  nice level of the build (default 10)
#   REIFY_MAIN_CHECKOUT         the main checkout (scripts/lib_main_checkout.sh)
#
# Exit: 0 current or installed; 1 a stage failed (named on stderr); 2 usage.
# Design and rationale: docs/architecture-audit/f-infra-design.md §11.1.6.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
MAX_PASSES=5

usage() {
    cat <<'USAGE'
Usage: scripts/reify-audit-reinstall.sh [--no-escalate] [--help]

Install reify-audit (default ~/.cargo/bin/reify-audit) from committed main when
its build record shows the source changed; otherwise do nothing.

  --no-escalate  report a failure on stderr only; file no escalation
  --help         show this help

Exit: 0 current or installed; 1 a stage failed; 2 usage.
USAGE
}

ESCALATE=1
for arg in "$@"; do
    case "$arg" in
        --no-escalate) ESCALATE=0 ;;
        -h|--help) usage; exit 0 ;;
        *)
            echo "reify-audit-reinstall: unknown argument '$arg'" >&2
            usage >&2
            exit 2
            ;;
    esac
done

# shellcheck source=scripts/lib_main_checkout.sh
source "$SCRIPT_DIR/lib_main_checkout.sh"
# shellcheck source=scripts/lib_git_env_scrub.sh
source "$SCRIPT_DIR/lib_git_env_scrub.sh"
# shellcheck source=scripts/reify-audit-freshness.sh
source "$SCRIPT_DIR/reify-audit-freshness.sh"

for _var in $REIFY_GIT_ENV_SCRUB_VARS; do
    unset "$_var"
done
# A systemd --user transient unit need not carry the login PATH.
PATH="$HOME/.cargo/bin:$PATH"
unset CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR CARGO_BUILD_TARGET RUSTC_WRAPPER CARGO_BUILD_RUSTC_WRAPPER
export CARGO_INCREMENTAL=0

# sccache_server_answers — whether an sccache server already accepts clients at
# the address an sccache client would use. Probes only; never starts a server.
sccache_server_answers() {
    if [ -n "${SCCACHE_SERVER_UDS:-}" ]; then
        python3 -I -c 'import socket, sys; socket.socket(socket.AF_UNIX).connect(sys.argv[1])' \
            "$SCCACHE_SERVER_UDS" 2>/dev/null
    else
        timeout 5 bash -c 'exec 3<>"/dev/tcp/127.0.0.1/$1"' _ "${SCCACHE_SERVER_PORT:-4226}" 2>/dev/null
    fi
}

# Use the host's running sccache server, never start one: a server this run
# started would die with the unit's cgroup when the run ends, under every other
# build connected to it, and would run at sccache's default cache cap.
if command -v sccache >/dev/null 2>&1 && sccache_server_answers; then
    export RUSTC_WRAPPER=sccache
fi

MAIN="$(reify_main_checkout "$SCRIPT_DIR")" || {
    echo "reify-audit-reinstall: cannot resolve the main checkout (set REIFY_MAIN_CHECKOUT)" >&2
    exit 1
}
AUDIT_BIN="${REIFY_AUDIT_BIN:-$HOME/.cargo/bin/reify-audit}"
WORK="${REIFY_AUDIT_REINSTALL_HOME:-${XDG_CACHE_HOME:-$HOME/.cache}/reify-audit-install}"
SRC="$WORK/src"
LOG="$WORK/build.log"
METADATA="$WORK/metadata.json"
STATE="$WORK/escalated"
BUILD_RECORD="$SCRIPT_DIR/reify_audit_build_record.py"

mkdir -p "$WORK"
# Blocking: a second caller waits, then finds the record current.
exec 9>"$WORK/lock"
flock 9

fail() {
    local stage="$1" target="$2"
    echo "reify-audit-reinstall: $stage failed${target:+ at main $target}; log: $LOG" >&2
    tail -n 20 "$LOG" >&2 2>/dev/null || true
    if [ "$ESCALATE" = 1 ]; then
        python3 "$SCRIPT_DIR/reify-audit-reinstall-escalate.py" \
            --mcp-config "$MAIN/.mcp.json" \
            --state-file "$STATE" \
            --bin "$AUDIT_BIN" \
            --repo "$MAIN" \
            --failing-commit "$target" \
            --stage "$stage" \
            --log "$LOG" >&2 \
            || echo "reify-audit-reinstall: the failure could not be escalated (reason above)" >&2
    fi
    exit 1
}

resolve_main() {
    git -C "$MAIN" rev-parse --verify --quiet 'refs/heads/main^{commit}'
}

resolve_main_or_fail() {
    local sha
    if ! sha="$(resolve_main 2>>"$LOG")"; then
        echo "== resolve-main: cannot resolve refs/heads/main in $MAIN" >>"$LOG"
        fail resolve-main ""
    fi
    printf '%s\n' "$sha"
}

# cargo_in_source [--throttled] <cargo args...> — run cargo in the build
# checkout by the canon trampoline's own rule: through the tree's
# scripts/canon_run.py when it has one, plain cargo otherwise.
cargo_in_source() {
    local -a prefix=()
    if [ "$1" = "--throttled" ]; then
        shift
        prefix=(nice -n "${REIFY_AUDIT_REINSTALL_NICE:-10}")
        if command -v ionice >/dev/null 2>&1; then
            prefix+=(ionice -c 2 -n 7)
        fi
    fi
    local -a cargo=(cargo)
    if [ -f "$SRC/Cargo.lock" ] && [ -f "$SRC/scripts/canon_run.py" ]; then
        cargo=(/usr/bin/python3 -I "$SRC/scripts/canon_run.py" cargo)
    fi
    # 9>&-: no process the build leaves behind may inherit, and so hold, the
    # run lock.
    (cd "$SRC" && "${prefix[@]}" "${cargo[@]}" "$@") 9>&-
}

# An explicit --git-dir: a broken $SRC/.git must fail here, never send git up
# the directory tree to force a checkout in some enclosing repository.
detach_source_at() {
    git --git-dir="$SRC/.git" --work-tree="$SRC" \
        -c core.hooksPath=/dev/null -c gc.auto=0 -c advice.detachedHead=false \
        checkout --quiet --force --detach "$1"
}

# checkout_source <target> — the build checkout, detached at <target>. A
# checkout that cannot get there (absent, or left broken by an interrupted
# clone) is cloned afresh, once, so a broken cache heals on the next run.
checkout_source() {
    local target="$1"
    if [ -e "$SRC/.git" ] && detach_source_at "$target"; then
        return 0
    fi
    echo "cloning $MAIN afresh into $SRC"
    rm -rf "$SRC"
    git -c core.hooksPath=/dev/null clone --quiet --shared --no-checkout --single-branch \
        --branch main "$MAIN" "$SRC" || return 1
    detach_source_at "$target"
}

build_release() {
    cargo_in_source --throttled build --release --locked -p reify-audit --bin reify-audit
}

take_metadata() {
    cargo_in_source metadata --format-version 1 --locked --offline >"$METADATA"
}

install_binary() {
    local built="$SRC/target/release/reify-audit" bin_dir tmp
    if [ ! -x "$built" ]; then
        echo "the build left no executable $built"
        return 1
    fi
    bin_dir="$(dirname "$AUDIT_BIN")"
    mkdir -p "$bin_dir" || return 1
    tmp="$(mktemp "$bin_dir/.reify-audit.XXXXXX")" || return 1
    if cp "$built" "$tmp" && chmod 0755 "$tmp" && mv -f "$tmp" "$AUDIT_BIN"; then
        return 0
    fi
    rm -f "$tmp"
    return 1
}

write_record() {
    python3 "$BUILD_RECORD" write --bin "$AUDIT_BIN" --commit "$1" --metadata "$METADATA"
}

# The crate's other bins, left in the bin dir by an earlier `cargo install`,
# would otherwise sit there stale forever. Best-effort.
prune_other_bins() {
    local bin_dir name
    bin_dir="$(dirname "$AUDIT_BIN")"
    while IFS= read -r name; do
        case "$name" in
            ""|.|..|*/*) continue ;;
        esac
        rm -f -- "$bin_dir/$name"
    done < <(python3 "$BUILD_RECORD" other-bins --metadata "$METADATA" 2>>"$LOG" || true)
}

# run_stage <stage> <target> <function> [args...] — append the function's
# output to the build log; on failure, fail naming the stage.
run_stage() {
    local stage="$1" target="$2"
    shift 2
    echo "== $stage" >>"$LOG"
    "$@" >>"$LOG" 2>&1 || fail "$stage" "$target"
}

install_from() {
    local target="$1"
    : >"$LOG"
    run_stage checkout "$target" checkout_source "$target"
    run_stage build "$target" build_release
    run_stage metadata "$target" take_metadata
    run_stage install "$target" install_binary
    run_stage record "$target" write_record "$target"
    prune_other_bins
    rm -f "$STATE"
    echo "reify-audit-reinstall: installed $AUDIT_BIN from $target"
}

target="$(resolve_main_or_fail)"
pass=1
while :; do
    if [ -x "$AUDIT_BIN" ] && verdict="$(reify_audit_record_verdict "$AUDIT_BIN" "$MAIN" "$target")"; then
        echo "reify-audit-reinstall: current: $verdict"
    else
        install_from "$target"
    fi
    moved="$(resolve_main_or_fail)"
    [ "$moved" != "$target" ] || break
    if [ "$pass" -ge "$MAX_PASSES" ]; then
        echo "reify-audit-reinstall: main still moving after $MAX_PASSES passes; installed from $target, the next landing re-runs this" >&2
        break
    fi
    pass=$((pass + 1))
    target="$moved"
done
