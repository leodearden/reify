#!/usr/bin/env bash
# verify-pipeline-guard.sh — classifier oracle for the dark-factory merge-worker
# trivial-pass fast-path.
#
# Subcommands:
#   requires-full-gate [file...]  — read repo-relative changed-file paths from
#                                   "$@" (if any) or newline-separated stdin.
#                                   Caller path-form contract: pass clean
#                                   repo-relative paths (as emitted by 'git
#                                   diff --name-only').  Leading './' is
#                                   stripped defensively; absolute paths and
#                                   '../' forms will NOT match.
#                                   Exit 0 if ANY path is load-bearing (full gate
#                                   REQUIRED — do NOT fast-path the diff).
#                                   Exit 1 if none are load-bearing (fast-path safe).
#                                   Prints the first matched path to stdout for
#                                   diagnostics.
#   --list                        — print the canonical load-bearing path set,
#                                   one repo-relative path per line, sorted-unique:
#                                   the static clauses plus the planner's
#                                   --print-gates set. Exit 1 with EMPTY stdout
#                                   when --print-gates fails (see FAILS CLOSED
#                                   below): it cannot print a set it does not have.
#   is-registered <path>          — read-only membership query over reify's
#                                   registries: exit 0 if <path> is registered
#                                   as load-bearing by ANY route below, 1 if it
#                                   is registered by none, 2 on a usage error.
#                                   Exit 1 too when the planner set is needed and
#                                   --print-gates fails: registration cannot be
#                                   certified (see FAILS CLOSED below).
#                                   Takes EXACTLY ONE path (no stdin mode); zero
#                                   or two-or-more is exit 2 — see the arity note
#                                   under the matched sets below. Writes NOTHING
#                                   to stdout on either verdict route; the
#                                   which-registry diagnostic goes to stderr.
#                                   CAUTION — EXIT 0 HERE MEANS "REGISTERED",
#                                   NOT "FULL GATE REQUIRED". This subcommand
#                                   and requires-full-gate share an exit-0
#                                   spelling and answer DIFFERENT questions: a
#                                   path registered only as a
#                                   verify-pipeline-infra-tests.txt row is
#                                   load-bearing at the cheaper SURGICAL cost
#                                   point (it SELECTS its guarding infra test at
#                                   task scope) and is deliberately still exit 1
#                                   for requires-full-gate. Never route a diff
#                                   on this subcommand's exit code.
#                                   MATCHED SETS: the static load-bearing set
#                                   (clauses 1-5 below) UNION the open-ended
#                                   tests/infra/*.{sh,py} glob UNION the
#                                   ACTIVE-ROW KEYS of
#                                   scripts/verify-pipeline-infra-tests.txt UNION
#                                   the planner's --print-gates set, consulted
#                                   last.
#                                   Deliberately WIDER than the two registries:
#                                   a path load-bearing by any existing route
#                                   must answer 0, or the anti-drift sweep that
#                                   consumes this (tests/infra/test_verify_pipeline_guard.sh
#                                   Pair C clause (d), task 6857) reds on a
#                                   legitimate registration. The map keys are
#                                   read LAZILY here and are never folded into
#                                   the requires-full-gate set.
#
# Exit-code contract:
#   0 — full gate REQUIRED (at least one load-bearing file in the diff)
#   1 — fast-path safe (no load-bearing file found)
#   2 — usage error (unknown subcommand or flag)
# For is-registered the 0/1 pair re-reads as REGISTERED / NOT REGISTERED, or
# not certified when the planner clause failed (2 is unchanged). Same three
# codes, different question — see its CAUTION above.
# For --list, 1 means the planner clause failed and nothing was printed.
#
# The load-bearing set is the union of:
#   anchor:   scripts/verify.sh (always load-bearing)
#   manifest: all non-comment/non-blank lines in scripts/verify-pipeline-paths.txt
#   sourced:  scripts/<lib> for each 'source "$SCRIPT_DIR/<lib>"' line in verify.sh
#             (auto-derived live; self-healing — future sourced libs are
#             automatically load-bearing without any manifest edit)
#   emitted:  every repo-relative *.sh path written LITERALLY in an add() /
#             add_tool() plan-emission statement of verify.sh, whatever
#             directory it lives in (scripts/, tests/, …): the gate scripts the
#             bash plan runs but never `source`s (task 6320; the #4618/#4624 ->
#             #4288 ambush class, doc-side analogue in 'doc-sync' below). It
#             reads source text only, so a path assembled through a variable is
#             invisible to it; the planner clause covers the Python plan's steps.
#             This clause and 'sourced' are deleted at the S18 cutover (ζ), when
#             the planner clause becomes the derivation.
#   planner:  every path `verify.py --print-gates` prints — the gate path each
#             of the Python planner's step emitters declares, and the planner's
#             own inputs (its modules, scripts/verify.py,
#             scripts/reify_path_attribution.py and the bash libs and data files
#             it declares as seams). Derived by the planner from its
#             declarations, so a new emitter or seam needs no edit here.
#             Consulted LAZILY, after every other clause has missed, and FAILS
#             CLOSED: when the printer exits non-zero, times out, prints no
#             non-blank line or cannot be captured, each subcommand gives the
#             answer that claims least. requires-full-gate exits 0 (full gate)
#             and --list exits 1 with empty stdout, each after writing
#             `verify-pipeline-guard.sh: --print-gates failed (<reason>) —
#             requiring the full gate` to stderr (S18 κ #9100; PRD
#             docs/prds/v0_6/verify-structured-plan-and-role-table.md D12).
#             is-registered exits 1, after the same line ending
#             `— registration not certified`: for it exit 0 is the permissive
#             answer ("registered"), which would let its anti-drift consumers
#             pass on a path no route was seen to register.
#   doc-sync: docs cross-referenced by tests/infra doc-sync checks, from
#             scripts/doc-sync-paths.txt (the doc-side analogue of the
#             manifest source above — see that file's header for the
#             TRADEOFF BREADCRUMB: exit-0 here is the safe-default full-gate
#             route; a cheaper citing-test-subset alternative is supplied
#             separately via scripts/verify-pipeline-infra-tests.txt)
#   infra-tests: ANY tests/infra/*.{sh,py} path (open-ended glob, matched in
#             code — not enumerable in --list; not a manifest line, since the
#             literal-per-file manifest cannot cover not-yet-existent infra
#             tests). A new/renamed infra test changes the merge-gate suite
#             itself, so it is definitionally never config-only (task 5256;
#             recurrence prevention for the 2026-07-19 5247/5249 incident,
#             PRD docs/prds/merge-gate-health.md W3a). The `.py` half is task
#             7626: under Arm 2 of the bash-to-Python migration policy a
#             member's body moves into a `.py` sibling behind a thin `.sh`
#             wrapper, so the language of the file no longer tracks whether it
#             is load-bearing — only the directory does. The regex, and why the
#             extension set is CLOSED and not `test_`-prefixed: _INFRA_GLOB_ERE.
#
# Environment knobs:
#   REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH — override path to the verify.sh that
#             the sourced-lib clause (3) and the emitted-gate clause (4) read
#             (testability / operator override; mirrors the REIFY_* knob idiom
#             used throughout verify.sh and its libs). Read-only: the file is
#             parsed, never run. Deleted with those clauses at ζ.
#   REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES — a bash script the planner clause
#             runs as `bash <it>` in place of `_print_gates_cmd`'s default
#             (/usr/bin/python3 -I -B scripts/verify.py --print-gates); it
#             prints repo-relative paths, one per line. For fixtures.
#   REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES_TIMEOUT — seconds; the bound on
#             that one fork (default 45, under `timeout -k 5`). This guard runs
#             on every dark-factory merge-worker classification, so a wedged
#             planner must not hang it; on expiry the planner clause fails
#             closed.
#   REIFY_VERIFY_PIPELINE_GUARD_DOC_SYNC_PATHS — override path to the doc-sync
#             manifest (testability / synthetic-injection + operator override;
#             mirrors REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH above). Defaults to
#             scripts/doc-sync-paths.txt.
#   REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP — override path to the
#             citing-test map read by `is-registered` clause (iii)
#             (testability / synthetic-injection + operator override; the exact
#             sibling of the doc-sync knob above, same
#             ${VAR:-$SCRIPT_DIR/...} default shape and same graceful
#             degradation to "no keys" when the file is absent). Defaults to
#             scripts/verify-pipeline-infra-tests.txt.
#             Read-only: the map is parsed, never executed, and nothing named
#             in it is run.
#             It affects `is-registered` ONLY. requires-full-gate and --list
#             never read this map, by design (see the is-registered arm's note
#             (1)), so setting this knob cannot change any diff verdict.
#
# Usage by the dark-factory merge worker (cross-repo seam — wiring tracked
# separately; reify ships the oracle, dark-factory does the wiring):
#
#   exit_code=0
#   # $result holds the first matched load-bearing path (diagnostics on the
#   # exit-0 route only; the $exit_code branch below is what decides routing).
#   result=$(bash scripts/verify-pipeline-guard.sh requires-full-gate "${changed_files[@]}" < /dev/null) || exit_code=$?
#   # `< /dev/null`: an empty changed_files array expands to zero positional
#   # args, and with zero args the oracle falls back to reading stdin (see
#   # requires-full-gate above) — the redirect keeps a legitimate empty-diff
#   # call from blocking on an inherited/open caller stdin.
#   if [ "$exit_code" -eq 0 ]; then
#       : # Route to full --scope all gate (or run drift guards at minimum)
#   elif [ "$exit_code" -eq 1 ]; then
#       : # Config-only fast-path safe
#   else
#       : # exit 2 = usage error (mis-invocation, not a diff verdict): treat
#         # as full gate, fail-closed, and log loudly — never fall through
#         # silently.
#   fi
#
#   CAVEAT: `exit_code=0; result=$(...) || exit_code=$?` is NOT optional
#   boilerplate — a bare `result=$(...); exit_code=$?` (without the `||`)
#   would abort the caller's shell AT THE ASSIGNMENT under `set -e` whenever
#   the oracle exits non-zero (exit 1 = fast-path safe is the oracle's
#   normal non-zero outcome), because a command-substitution assignment is a
#   simple command for errexit purposes and the shell never reaches the
#   following `exit_code=$?` line. The `||` list exempts the assignment
#   from errexit.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# ---------------------------------------------------------------------------
# Build the load-bearing set _SET (newline-separated, deduped at list time)
# ---------------------------------------------------------------------------

# 1. Anchor: scripts/verify.sh is always load-bearing.
_SET="scripts/verify.sh"

# 2. Static manifest: non-comment/non-blank lines from verify-pipeline-paths.txt.
_MANIFEST="$SCRIPT_DIR/verify-pipeline-paths.txt"
if [ -f "$_MANIFEST" ]; then
    while IFS= read -r _line; do
        case "$_line" in
            '#'* | '') continue ;;
        esac
        _SET="${_SET}"$'\n'"${_line}"
    done < "$_MANIFEST"
fi

# 3. Live sourced-lib derivation: append scripts/<lib> for each
#    'source "$SCRIPT_DIR/<lib>"' statement in verify.sh.
#    The anchored grep matches real source STATEMENTS only (not comment
#    mentions), inheriting the same hardening as make_branch_fixture's preflight
#    in tests/infra/test_verify_throughput.sh.
#    REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH overrides the verify.sh path
#    for testability (synthetic-lib injection) and operator use.
_verify_sh="${REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH:-$SCRIPT_DIR/verify.sh}"
if [ -f "$_verify_sh" ]; then
    while IFS= read -r _lib; do
        [ -z "$_lib" ] && continue
        _SET="${_SET}"$'\n'"scripts/${_lib}"
    done < <(grep -E '^[[:space:]]*source "\$SCRIPT_DIR/' "$_verify_sh" \
             | sed -n 's|.*source "\$SCRIPT_DIR/\([^"]*\)".*|\1|p')
fi

# --- *.sh path extraction for the emitted-gate clause (4) -------------------
# Reads candidate lines on stdin, writes one normalized repo-relative *.sh path
# per match on stdout. `grep` exits 1 on no match, which is a legitimate empty
# result here, not an error — clause 4 consumes this in a process substitution
# whose status the enclosing shell never inspects.
#
#   (i) '(^|[^A-Za-z0-9_./-])' LEFT and '([^A-Za-z0-9_.-]|$)' RIGHT path
#   boundaries. Without the left one, grep -o matches the 'scripts/x.sh' TAIL of
#   an 'other/scripts/x.sh' and collapses it to the top-level 'scripts/x.sh',
#   promoting an unrelated script. Without the right one — the character class
#   contains '.' — a 'scripts/x.sha256sums' backtracks to a 'scripts/x.sh'
#   match, the same over-match on the other side. Each class consumes one
#   adjacent character, which the fully-anchored sed capture then strips along
#   with any './' prefix. (The in-code infra-test glob carries the left property
#   via its '^' anchor.)
#
#   (ii) The '+(/…)+' shape requires the path to be DIRECTORY-QUALIFIED, which
#   is what keeps a bare basename inside a plan line's diagnostic string
#   ("WARNING: sync_comments_test.sh not found") out of the derived set.
#
# Both properties are pinned by Pair E (c) in
# tests/infra/test_verify_pipeline_guard.sh: the 'other/scripts/zzz-nested.sh'
# and 'scripts/zzz-right.sha256sums' cases.
_SH_PATH_ERE='(^|[^A-Za-z0-9_./-])(\./)?[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)+\.sh([^A-Za-z0-9_.-]|$)'
_SH_PATH_NORMALIZE_SED='s|^[^A-Za-z0-9_./-]?(\./)?([A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)+\.sh)[^A-Za-z0-9_.-]?$|\2|'
_extract_sh_paths() {
    grep -oE "$_SH_PATH_ERE" | sed -E "$_SH_PATH_NORMALIZE_SED"
}

# INFRA-TEST GLOB — the open-ended clause's ONE regex, consulted by BOTH the
# `requires-full-gate` and the `is-registered` arm of the dispatch below. It
# used to live inline in each, the second carrying only a comment saying "same
# regex requires-full-gate carries"; a comment is not an enforcement, and task
# 7626's review found precisely the drift that invites. One constant now, two
# consumers — a widening applied here cannot reach one arm and miss the other.
#
# '[^/]*' is a SINGLE-DIRECTORY anchor: tests/infra/sub/nested.sh is not a
# member of the infra-test suite and must not route to the full gate.
#
# '(sh|py)' AND NOT '.sh' (task 7626). Arm 2 of the bash-to-Python migration
# policy (docs/notes/infra-test-bash-to-python-migration-policy.md) moves an
# EXISTING gate member's body into a `.py` sibling behind a thin
# `test_<name>.sh` wrapper, so the assertions that make a member load-bearing
# came to live in a file the `.sh`-only form could not match: the wrapper
# routed to the full gate while an edit to the hundreds of lines it delegates
# to classified as config-only. The extension set is deliberately CLOSED —
# "any file under tests/infra" would drag every fixture and .manifest into the
# gate — and deliberately NOT restricted to a `test_` prefix, because
# tests/infra/cpu_gov_instrument.py is a live load-bearing Python helper driven
# directly by test_cpu_load_governance.sh, the exact analogue of test_helpers.sh
# on the bash side. Pinned by Pair D (k)-(r) in
# tests/infra/test_verify_pipeline_guard.sh.
_INFRA_GLOB_ERE='^tests/infra/[^/]*\.(sh|py)$'

# 4. Live emitted-gate derivation (task 6320): append every repo-relative
#    *.sh path invoked by verify.sh's EMITTED plan lines (add()/add_tool(),
#    the only two PLAN+= sites). These gate scripts are never `source`d, so
#    clause 3 cannot see them; without this clause a gate-script-only diff is
#    fast-path eligible (measured exit 1 at HEAD fee75336ca for
#    check-manifold-deps.sh and six siblings, while task 6243's two hand-added
#    manifest rows were the only covered ones). Self-healing: a future emitted
#    gate needs no verify-pipeline-paths.txt row.
#    Ordered immediately after clause 3 because the two live verify.sh
#    derivations share the $_verify_sh resolved just above, so the
#    REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH override applies to both with no
#    second env knob.
#    NOT scripts/-only: tests/sync_comments_test.sh (grep `sync_comments_test.sh`
#    in scripts/verify.sh) is an
#    emitted gate of the identical ambush class living outside scripts/, and a
#    prefix-restricted clause missed it (measured exit 1). Deriving any
#    directory-qualified *.sh keeps the clause honest about the whole class.
#    tests/infra/*.sh paths so derived (run_all.sh) are a harmless duplicate of
#    the in-code infra-test glob clause at the dispatch site below — the set is
#    sort -u'd here, and that clause matches by regex regardless.
#    LIMITATION: literal paths only — see the header's 'emitted' bullet.
if [ -f "$_verify_sh" ]; then
    while IFS= read -r _gate; do
        [ -z "$_gate" ] && continue
        _SET="${_SET}"$'\n'"${_gate}"
    #    The '^[[:space:]]*add(_tool)?[[:space:]]+' prefilter is a STATEMENT
    #    anchor and load-bearing: it matches real plan-emission statements
    #    only, never a '#'-prefixed comment mention — the same hardening clause
    #    3's source-statement grep carries. The exclusion comes from the
    #    leading-'add' anchor ALONE, which is why no quote character is
    #    required: `add './scripts/x.sh'` is a live idiom (grep -E
    #    "^\s*add(_tool)? '" scripts/verify.sh), pinned both ways in Pair E (c).
    #    The path boundaries are _extract_sh_paths' (see its comment). (This
    #    note sits at the tail of the loop body because bash admits no comment
    #    between `done` and its `< <(...)` redirect.)
    done < <(grep -E '^[[:space:]]*add(_tool)?[[:space:]]+' "$_verify_sh" \
             | _extract_sh_paths)
fi

# 5. Doc-sync manifest: non-comment/non-blank lines from doc-sync-paths.txt —
#    operational docs cross-referenced by tests/infra doc-sync checks (see
#    that file's header for the full rationale and the tradeoff breadcrumb).
#    REIFY_VERIFY_PIPELINE_GUARD_DOC_SYNC_PATHS overrides the manifest path
#    for testability (synthetic-doc injection) and operator use.
_doc_sync_paths="${REIFY_VERIFY_PIPELINE_GUARD_DOC_SYNC_PATHS:-$SCRIPT_DIR/doc-sync-paths.txt}"
if [ -f "$_doc_sync_paths" ]; then
    while IFS= read -r _line; do
        case "$_line" in
            '#'* | '') continue ;;
        esac
        _SET="${_SET}"$'\n'"${_line}"
    done < "$_doc_sync_paths"
fi

# Sort and deduplicate the STATIC set — clauses 1-5 (a lib in both the
# manifest and sourced is fine). The planner clause below is deliberately NOT
# folded in: it forks, so it is consulted lazily, at the dispatch sites whose
# answer depends on it.
_SORTED_SET="$(printf '%s\n' "$_SET" | sort -u)"

# ---------------------------------------------------------------------------
# The planner clause: the Python planner's --print-gates set (S18 κ #9100)
# ---------------------------------------------------------------------------
#
# What it covers and the fail-closed rule: the header's 'planner' bullet. A
# broken planner must never make its own inputs fast-path-safe, so a failure
# yields no set and a reason, and every subcommand that needs the set answers
# in the safe direction after print_gates_failure.
#
# LAZY and MEMOIZED: consulted only after every static clause has missed, and
# forked at most once per guard process. Laziness cannot change a verdict: the
# only answers it skips are exit 0s a static clause already settled.
#
# The fork runs under a REIFY_*/DF_* scrub, so the caller's environment cannot
# shape the planner — verify.py validates DF_VERIFY_ROLE on every run and exits
# 64 on a bogus one, which would fail the guard closed for every diff. The
# guard's own knobs are read by this shell before the fork. `</dev/null` keeps
# the fork off the guard's stdin. The output is captured to files, not a pipe:
# `timeout` bounds the process, not a reader, and a regular file EOFs at its
# size even when a grandchild that escaped the process group still holds it.
if [ -n "${REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES:-}" ]; then
    _print_gates_cmd=(bash "$REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES")
else
    _print_gates_cmd=(/usr/bin/python3 -I -B "$SCRIPT_DIR/verify.py" --print-gates)
fi
_print_gates_timeout="${REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES_TIMEOUT:-45}"
_PRINTED_SET=""
_PRINT_GATES_FAILURE=""
_PRINT_GATES_STDERR=""
_PRINT_GATES_DONE=0

# derive_print_gates — fill _PRINTED_SET (sorted-unique non-blank lines), or
# leave it empty and set _PRINT_GATES_FAILURE to the reason.
derive_print_gates() {
    if [ "$_PRINT_GATES_DONE" -eq 1 ]; then
        return 0
    fi
    _PRINT_GATES_DONE=1
    local _env_scrub=() _v _out _err _rc=0
    while IFS= read -r _v; do
        _env_scrub+=( -u "$_v" )
    done < <(compgen -e | grep -E '^(REIFY|DF)_' || true)
    if ! _out="$(mktemp)" || ! _err="$(mktemp)"; then
        rm -f "${_out:-}"
        _PRINT_GATES_FAILURE="could not create a capture file"
        return 0
    fi
    env "${_env_scrub[@]+"${_env_scrub[@]}"}" \
        timeout -k 5 "$_print_gates_timeout" "${_print_gates_cmd[@]}" \
        >"$_out" 2>"$_err" </dev/null || _rc=$?
    _PRINT_GATES_STDERR="$(cat "$_err")"
    _PRINTED_SET="$(sed '/^[[:space:]]*$/d' "$_out" | sort -u)"
    rm -f "$_out" "$_err"
    case "$_rc" in
        0) [ -n "$_PRINTED_SET" ] || _PRINT_GATES_FAILURE="printed no paths" ;;
        124 | 137) _PRINT_GATES_FAILURE="timed out after ${_print_gates_timeout}s" ;;
        *) _PRINT_GATES_FAILURE="exit $_rc" ;;
    esac
    if [ -n "$_PRINT_GATES_FAILURE" ]; then
        _PRINTED_SET=""
    fi
}

# print_gates_failure <consequence> — relay the printer's stderr, then name
# the failure and what the subcommand answers instead.
print_gates_failure() {
    if [ -n "$_PRINT_GATES_STDERR" ]; then
        printf '%s\n' "$_PRINT_GATES_STDERR" >&2
    fi
    printf 'verify-pipeline-guard.sh: --print-gates failed (%s) — %s\n' \
        "$_PRINT_GATES_FAILURE" "$1" >&2
}

# ---------------------------------------------------------------------------
# SURGICAL registry: active-row keys of verify-pipeline-infra-tests.txt
# ---------------------------------------------------------------------------
#
# Reify's SECOND registration cost point (task 4955). A row here does not route
# the diff to the full --scope all gate; it makes verify.sh SELECT the row's
# guarding infra test at task scope. That is a first-class registration, just a
# cheaper and more precise one — which is why `is-registered` counts it and
# `requires-full-gate` deliberately does not.
#
# READ LAZILY, by the is-registered arm ONLY. These keys are never appended to
# _SET: see that arm's note (1) for why folding them in would be a throughput
# regression and a silent rewrite of the cross-repo merge-worker contract.
#
# REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP overrides the map path for
# testability (synthetic-row injection) and operator use — the exact sibling of
# the REIFY_VERIFY_PIPELINE_GUARD_DOC_SYNC_PATHS idiom at clause 5, and READ-ONLY
# (see the header entry).
_infra_tests_map="${REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP:-$SCRIPT_DIR/verify-pipeline-infra-tests.txt}"

# registry_keys — print one active-row KEY per line (unsorted, possibly empty).
#
# THE PARSE BELOW IS A DELIBERATE MIRROR of verify.sh's select_infra_tests()
# (grep `^select_infra_tests() {` in scripts/verify.sh) and MUST NOT DRIFT FROM
# IT. Specifically: same active-row filter, same two-field `read`, and the same
# requirement that BOTH fields be non-empty. A one-field row selects no test, so
# treating it as a registration would let the anti-drift sweep pass on a path
# whose "registration" buys nothing — the query point must not disagree with the
# consumer about what an active row means. Only the FIRST field is a key; the
# second is a test-selection glob, not a registered artifact.
#
# A missing map degrades to "no keys" rather than erroring, the same
# graceful-degradation shape select_infra_tests() and clause 5 already use.
registry_keys() {
    local _line _artifact _glob
    [ -f "$_infra_tests_map" ] || return 0
    while IFS= read -r _line; do
        read -r _artifact _glob <<< "$_line"
        [ -n "$_artifact" ] || continue
        [ -n "$_glob" ]     || continue
        printf '%s\n' "$_artifact"
    done < <(grep -v '^\s*#' "$_infra_tests_map" | grep -v '^\s*$')
}

# ---------------------------------------------------------------------------
# Subcommand dispatch
# ---------------------------------------------------------------------------

_subcmd="${1:-}"

case "$_subcmd" in
    --list)
        derive_print_gates
        if [ -n "$_PRINT_GATES_FAILURE" ]; then
            print_gates_failure "requiring the full gate"
            exit 1
        fi
        printf '%s\n%s\n' "$_SORTED_SET" "$_PRINTED_SET" | sort -u
        exit 0
        ;;
    requires-full-gate)
        shift
        # Collect all candidates from args or stdin, then do ONE grep pass —
        # O(N+M) instead of O(N*M) per-candidate subshell pipelines.
        if [ "$#" -gt 0 ]; then
            _raw=$(printf '%s\n' "$@")
        else
            # Stdin mode: newline-separated paths — supports large diffs that
            # would exceed ARG_MAX if passed as positional arguments.
            _raw=$(cat)
        fi
        # Normalize: strip a leading './' so callers that pass './foo/bar'
        # match the clean repo-relative form in _SORTED_SET.  'git diff
        # --name-only' emits clean paths; this is defensive hardening.
        # Absolute paths and '../'-prefixed forms will NOT match.
        _normalized=$(printf '%s\n' "$_raw" | sed 's|^\./||')
        # Single-pass match: -f reads _SORTED_SET as fixed-string patterns,
        # -x anchors to the full line, -m1 short-circuits after the first hit.
        # '|| true' prevents set -e from aborting on no-match (grep exit 1).
        _match=$(printf '%s\n' "$_normalized" \
                 | grep -xF -m1 -f <(printf '%s\n' "$_SORTED_SET") 2>/dev/null \
                 || true)
        if [ -n "$_match" ]; then
            echo "$_match"
            exit 0
        fi
        # Infra-test glob clause (task 5256; PRD merge-gate-health.md W3a):
        # ANY tests/infra source path is definitionally load-bearing — a
        # new/renamed infra test changes the merge-gate suite itself, so an
        # infra-test diff is never config-only. Open-ended glob (matches infra
        # tests that don't exist yet), hence a special-case here rather than a
        # fixed-string manifest line. That rationale never depended on the
        # language, only on the directory, which is why task 7626 could widen
        # the set to `.py` (Arm 2 of the migration policy) by extending the
        # extension alternation and leaving every word above unchanged.
        # The regex itself — and why it is CLOSED at {sh, py} and not
        # `test_`-prefixed — is _INFRA_GLOB_ERE, shared with `is-registered`.
        _infra_match=$(printf '%s\n' "$_normalized" \
                       | grep -m1 -E "$_INFRA_GLOB_ERE" 2>/dev/null \
                       || true)
        if [ -n "$_infra_match" ]; then
            echo "$_infra_match"
            exit 0
        fi
        # LAST RESORT — the planner clause, the guard's only fork, consulted
        # only now that every static clause has missed. A failed printer fails
        # closed: full gate, stdout empty.
        derive_print_gates
        if [ -n "$_PRINT_GATES_FAILURE" ]; then
            print_gates_failure "requiring the full gate"
            exit 0
        fi
        _planner_match=$(printf '%s\n' "$_normalized" \
                         | grep -xF -m1 -f <(printf '%s\n' "$_PRINTED_SET") 2>/dev/null \
                         || true)
        if [ -n "$_planner_match" ]; then
            echo "$_planner_match"
            exit 0
        fi
        exit 1
        ;;
    is-registered)
        # Read-only membership query over reify's registries (task 6857, filed
        # from esc-6758-2). See the header's is-registered entry for the full
        # contract; the two things worth repeating at the code are:
        #
        #   (1) EXIT 0 HERE IS NOT "FULL GATE REQUIRED". The infra-tests map
        #       keys are read LAZILY inside this arm and are NEVER appended to
        #       _SET, so requires-full-gate's derived set and --list stay
        #       byte-identical. That is deliberate and load-bearing: folding
        #       the surgical registry into _SET would route every edit of every
        #       surgically registered artifact — including a prose note whose
        #       only coupling is one link-rot grep — to the full global
        #       --scope all gate, spending exactly the throughput the doc-sync
        #       clause's precision exists to protect and silently rewriting the
        #       cross-repo merge-worker contract that consumes exit 0.
        #       Pinned by the NO-LEAK assertions in Pair C (e) of
        #       tests/infra/test_verify_pipeline_guard.sh.
        #
        #   (2) IT FORKS ONLY AS A LAST RESORT. Clauses (i)-(iii) are
        #       fork-free; (iv), the planner's --print-gates set, forks once and
        #       only after they all miss. When the printer fails it answers
        #       exit 1, the opposite exit code to requires-full-gate's but the
        #       same rule: here exit 0 is the claim ("registered"), so a set the
        #       guard does not have cannot certify it.
        shift
        # ARITY: exactly one path. requires-full-gate uses ANY-semantics over
        # many paths because "does this DIFF need the gate" is genuinely a
        # disjunction; "is this path registered" reads as a conjunction, so a
        # multi-arg form would silently pick one of two plausible meanings.
        # Refusing >1 makes the surface state the question instead of guessing.
        # No stdin mode for the same reason — there is no set-shaped answer here.
        if [ "$#" -ne 1 ]; then
            printf '%s: is-registered takes EXACTLY ONE path (got %d); it is a\n' "$(basename "$0")" "$#" >&2
            printf '  single-path membership query, not a set predicate — there is no\n' >&2
            printf '  ANY/ALL reading to pick from, and no stdin mode. Query one path per call.\n' >&2
            exit 2
        fi
        # Same normalization idiom requires-full-gate uses: strip a leading
        # './' so './foo/bar' matches the clean repo-relative registered form.
        _query=$(printf '%s\n' "$1" | sed 's|^\./||')

        # MATCH IDIOM — capture-then-test with `|| true`, NOT `grep -q`, and the
        # `|| true` is NOT optional boilerplate. `set -o pipefail` is in force,
        # and every short-circuiting grep (-q / -m1) can close the pipe while
        # its producer is still writing; the producer then dies of SIGPIPE and
        # pipefail reports the pipeline as 141, turning a genuine MATCH into a
        # silent no-match. Measured here on clause (iii): `registry_keys | grep
        # -qxF <a-key-that-is-present>` returns 141, not 0. `|| true` absorbs
        # that, and the captured string — not the exit status — is the verdict.
        # This is the same idiom requires-full-gate's greps already use.
        #
        # (i) STATIC load-bearing set — clauses 1-5 (anchor, manifest,
        #     sourced libs, emitted-gate source text, doc-sync docs). Reused
        #     wholesale rather than re-derived, so this query and
        #     requires-full-gate can never disagree about the static set.
        _hit=$(printf '%s\n' "$_SORTED_SET" | grep -xF -m1 -- "$_query" 2>/dev/null || true)
        if [ -n "$_hit" ]; then
            printf 'is-registered: %s — registered via the static load-bearing set (--list)\n' "$_query" >&2
            exit 0
        fi
        # (ii) The open-ended infra-test glob clause, the SAME CONSTANT
        #      requires-full-gate consults (task 5256; widened to `.py` by
        #      7626) — shared, not restated, so the two arms cannot drift.
        _hit=$(printf '%s\n' "$_query" | grep -m1 -E "$_INFRA_GLOB_ERE" 2>/dev/null || true)
        if [ -n "$_hit" ]; then
            printf 'is-registered: %s — registered via the tests/infra/*.{sh,py} glob clause\n' "$_query" >&2
            exit 0
        fi
        # (iii) ACTIVE-ROW KEYS of the infra-tests map — the SURGICAL registry.
        _hit=$(registry_keys | grep -xF -m1 -- "$_query" 2>/dev/null || true)
        if [ -n "$_hit" ]; then
            printf 'is-registered: %s — registered SURGICALLY as a %s row (selects its guarding infra test at task scope; NOT a full-gate route)\n' \
                "$_query" "$(basename "$_infra_tests_map")" >&2
            exit 0
        fi
        # (iv) The planner's --print-gates set: consulted last; a failed
        #      printer certifies nothing.
        derive_print_gates
        if [ -n "$_PRINT_GATES_FAILURE" ]; then
            print_gates_failure "registration not certified"
            exit 1
        fi
        _hit=$(printf '%s\n' "$_PRINTED_SET" | grep -xF -m1 -- "$_query" 2>/dev/null || true)
        if [ -n "$_hit" ]; then
            printf "is-registered: %s — registered via the planner's --print-gates set\n" "$_query" >&2
            exit 0
        fi
        printf 'is-registered: %s — NOT registered. Searched: the static load-bearing set\n' "$_query" >&2
        printf '  (scripts/doc-sync-paths.txt, scripts/verify-pipeline-paths.txt and the live\n' >&2
        printf '  verify.sh derivations), the tests/infra/*.{sh,py} glob, the active rows of\n' >&2
        printf "  scripts/verify-pipeline-infra-tests.txt and the planner's --print-gates set.\n" >&2
        exit 1
        ;;
    *)
        printf 'Usage: %s requires-full-gate [file...] | is-registered <path> | --list\n' "$(basename "$0")" >&2
        printf '  requires-full-gate: exits 0 if any file is load-bearing (full gate required),\n' >&2
        printf '                      1 if none (fast-path safe); reads stdin when no args.\n' >&2
        printf '  is-registered: exits 0 if the ONE given path is registered as load-bearing by\n' >&2
        printf '                 any route (incl. a surgical verify-pipeline-infra-tests.txt row),\n' >&2
        printf '                 1 if by none or when --print-gates fails. NOT a full-gate\n' >&2
        printf '                 verdict — never route a diff on it.\n' >&2
        printf '  --list: print the canonical load-bearing path set (one path per line);\n' >&2
        printf '          exits 1 with nothing on stdout when --print-gates fails.\n' >&2
        exit 2
        ;;
esac
