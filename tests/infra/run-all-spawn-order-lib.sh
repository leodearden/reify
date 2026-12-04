#!/usr/bin/env bash
# tests/infra/run-all-spawn-order-lib.sh — the order in which run_all.sh's
# pool starts its members: heaviest first, by the expected durations in
# <infra-dir>/run-all-spawn-weights.manifest.
#
# Sourced, not executed. Defines functions only and exports nothing.
#
# Provides:
#   spawn_order <infra-dir> [name...]    prints the names, one per line:
#                                        weighted names heaviest first, then
#                                        unweighted names; ties and unweighted
#                                        names keep their input order; each
#                                        name exactly once.
#   spawn_weights <infra-dir>            prints the weights file's well-formed
#                                        rows as `<name> <seconds>`.
#   spawn_weights_malformed <infra-dir>  prints every other row, verbatim.
#
# Weights file format: `<test_basename> <seconds>` rows; comment (^\s*#) and
# blank lines are ignored. A row is well-formed when it has exactly two
# fields, the seconds are a positive integer with no leading zero, and its
# name has no earlier well-formed row.
#
# Start order never changes a verdict: a missing file, a malformed row or a
# row naming no given member changes only which member starts first.

if [ "${_REIFY_RUN_ALL_SPAWN_ORDER_LIB_SOURCED:-}" = "1" ]; then
    return 0 2>/dev/null || true
fi
_REIFY_RUN_ALL_SPAWN_ORDER_LIB_SOURCED=1

_spawn_weights_file() {
    printf '%s\n' "$1/run-all-spawn-weights.manifest"
}

# _spawn_weights_scan <valid|malformed> <infra-dir> — the one definition of a
# well-formed row (see the header).
_spawn_weights_scan() {
    local _mode="$1" _file
    _file="$(_spawn_weights_file "$2")"
    [ -f "$_file" ] || return 0
    awk -v mode="$_mode" '
        /^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
        NF == 2 && $2 ~ /^[1-9][0-9]*$/ && !($1 in seen) {
            seen[$1] = 1
            if (mode == "valid") print $1, $2
            next
        }
        mode == "malformed" { print }
    ' "$_file"
}

spawn_weights() {
    _spawn_weights_scan valid "$1"
}

spawn_weights_malformed() {
    _spawn_weights_scan malformed "$1"
}

spawn_order() {
    local _dir="$1"
    shift
    [ "$#" -gt 0 ] || return 0
    local -A _weight=()
    local _name _seconds _index=0
    while read -r _name _seconds; do
        _weight[$_name]="$_seconds"
    done < <(spawn_weights "$_dir")
    for _name in "$@"; do
        printf '%s\t%s\t%s\n' "${_weight[$_name]:-0}" "$_index" "$_name"
        _index=$((_index + 1))
    done | LC_ALL=C sort -t $'\t' -k1,1nr -k2,2n | cut -f3-
}
