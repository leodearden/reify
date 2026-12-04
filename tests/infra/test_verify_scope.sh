#!/usr/bin/env bash
# Infrastructure test for task 3766.
# Drift catcher for scripts/verify.sh's --scope staged picker.
#
# verify.sh's scope decision reads only `git diff --cached` + the declared
# OCCT-touching crate list (scripts/occt-touching-crates.txt) — it does NOT
# need a real cargo workspace. So each scenario runs in an isolated throwaway
# git repo containing just the three scripts, and we drive it with
# `--print-plan` (which runs nothing). This keeps the test hermetic and, in
# particular, never mutates the real repository index.
#
# Assertions encode the scope contract:
#   docs/md/yaml only      -> nothing heavy (RUN_RUST=0 RUN_GUI=0)
#   prd-gate .ri fixture   -> nothing heavy, UNLESS the basename is in
#                             verify.sh's _RUST_COUPLED_RI_FIXTURES (task 5536);
#                             for a rename, the R entry's SOURCE basename counts too
#   gui/src (frontend TS)  -> GUI only, no cargo (RUN_RUST=0 RUN_GUI=1)
#   non-OCCT crate         -> Rust+GUI, NO gated pass (RUN_OCCT_GATE=0)
#   OCCT-touching crate    -> gated + ungated (RUN_OCCT_GATE=1)
#   gui/src-tauri          -> Rust+GUI, OCCT-clean (RUN_OCCT_GATE=0)
#   Cargo.lock / unknown   -> conservative gate (RUN_OCCT_GATE=1)
#   MERGE_HEAD present     -> forces --scope all regardless of stage
#   vitest lane            -> tsc/npm-ci run whenever RUN_GUI=1, but the vitest runner (`gui-vitest-run.sh`)
#                             runs only when RUN_GUI_VITEST=1: a frontend-read
#                             path changed, or the affected-crate closure
#                             reaches reify-gui (or is unavailable) — task 7427
#
# SOURCE MODE: `source`-ing this file turns on set -euo pipefail, defines every
# helper and returns before the first scenario. No fixture is built and no EXIT
# trap is installed, so the caller owns cleanup (call `cleanup`). Helpers act
# only on fixtures their constructors built in this shell. Pinned by
# tests/infra/test_verify_scope_source_mode.py.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || { echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"; exit 1; }
source "$SCRIPT_DIR/test_helpers.sh"

[ -f "$SCRIPT_DIR/plan_capture_lib.sh" ] || { echo "ERROR: plan_capture_lib.sh not found at $SCRIPT_DIR/plan_capture_lib.sh"; exit 1; }
source "$SCRIPT_DIR/plan_capture_lib.sh"

[ -f "$SCRIPT_DIR/copy_list_preflight_lib.sh" ] || { echo "ERROR: copy_list_preflight_lib.sh not found at $SCRIPT_DIR/copy_list_preflight_lib.sh"; exit 1; }
source "$SCRIPT_DIR/copy_list_preflight_lib.sh"

_TMPDIRS=()
cleanup() { for d in "${_TMPDIRS[@]+${_TMPDIRS[@]}}"; do rm -rf "$d"; done; }

# Hermetic against the ambient REIFY_RELEASE_DELTA_SKIP knob (task #5280 zeta;
# dark-factory-orchestrator.yaml exports it into the whole merge-gate verify.sh
# process tree once armed). The knob is consulted ONLY under DF_VERIFY_ROLE=merge
# (scripts/verify.sh's _RELEASE_DELTA_SKIP block) and, when 1 on a delta-clean
# tree, swaps a captured release nextest pass for the frozen
# 'RELEASE-PASS: skipped (delta-clean)' marker. This file re-asserts
# DF_VERIFY_ROLE=merge inline for several --print-plan fixtures below (e.g.
# B-KLOC-merge, MG-B5, MG-B6A/B6B), so neutralize the knob for the WHOLE file
# exactly once here -- mirroring tests/infra/run_all.sh's pool-wide
# `export REIFY_RELEASE_DELTA_SKIP=0` -- rather than per-capture, so a future
# merge-role capture can't reintroduce the same masking gap (task 5460). A
# test that legitimately exercises the knob would set it inline per-command,
# which overrides this export.
export REIFY_RELEASE_DELTA_SKIP=0

# ===========================================================================
# Helpers. Every function this file declares is defined here (cleanup in the
# preamble above), before the source-mode return below, so sourcing the file
# yields all of them without running a scenario. Fixtures are BUILT in the
# scenario body, not here.
# ===========================================================================

# _require_fixture <var> <constructor-command> — succeed only if $<var> names a
# directory a constructor of THIS shell registered in _TMPDIRS. Otherwise name
# the calling helper, the variable, its value and the remedy, and return 1.
_require_fixture() {
    local _value="${!1:-}" _d
    if [ -n "$_value" ]; then
        for _d in "${_TMPDIRS[@]+"${_TMPDIRS[@]}"}"; do
            if [ "$_d" = "$_value" ]; then return 0; fi
        done
    fi
    printf "%s: \$%s is not a fixture this shell built (value: '%s'); run '%s' first\n" \
        "${FUNCNAME[1]:-_require_fixture}" "$1" "$_value" "$2" >&2
    return 1
}

# make_fixture VARNAME — create an isolated git repo with the three scripts
# verify.sh needs, writing its path to the named variable.
make_fixture() {
    local _var="$1" dir
    dir="$(mktemp -d)" || return 1
    _TMPDIRS+=("$dir")
    mkdir -p "$dir/scripts"
    cp "$REPO_ROOT/scripts/verify.sh" "$dir/scripts/verify.sh"
    cp "$REPO_ROOT/scripts/occt-scope-lib.sh" "$dir/scripts/occt-scope-lib.sh"
    cp "$REPO_ROOT/scripts/reify_path_attribution.py" "$dir/scripts/reify_path_attribution.py"
    cp "$REPO_ROOT/scripts/occt-touching-crates.txt" "$dir/scripts/occt-touching-crates.txt"
    cp "$REPO_ROOT/scripts/release-scope-lib.sh" "$dir/scripts/release-scope-lib.sh"
    cp "$REPO_ROOT/scripts/release-sensitive-crates.txt" "$dir/scripts/release-sensitive-crates.txt"
    cp "$REPO_ROOT/scripts/affected-crates-lib.sh" "$dir/scripts/affected-crates-lib.sh"
    cp "$REPO_ROOT/scripts/lib_test_semaphore.sh" "$dir/scripts/lib_test_semaphore.sh"
    cp "$REPO_ROOT/scripts/lib_slot_acquire.sh" "$dir/scripts/lib_slot_acquire.sh"
    cp "$REPO_ROOT/scripts/lib_event_log.sh"    "$dir/scripts/lib_event_log.sh"
    cp "$REPO_ROOT/scripts/lib_clock_stop.sh"   "$dir/scripts/lib_clock_stop.sh"
    cp "$REPO_ROOT/scripts/cpu-admit.sh" "$dir/scripts/cpu-admit.sh"
    cp "$REPO_ROOT/scripts/lib_proc_reaper.sh" "$dir/scripts/lib_proc_reaper.sh"
    cp "$REPO_ROOT/scripts/lib_git_env_scrub.sh" "$dir/scripts/lib_git_env_scrub.sh"
    cp "$REPO_ROOT/scripts/lib_main_checkout.sh" "$dir/scripts/lib_main_checkout.sh"
    cp "$REPO_ROOT/scripts/gen-nextest-config.sh" "$dir/scripts/gen-nextest-config.sh"
    cp "$REPO_ROOT/scripts/heavy-test-filter-lib.sh" "$dir/scripts/heavy-test-filter-lib.sh"
    cp "$REPO_ROOT/scripts/verify-pipeline-infra-tests.txt" "$dir/scripts/verify-pipeline-infra-tests.txt"
    mkdir -p "$dir/.config"
    cp "$REPO_ROOT/.config/nextest.toml" "$dir/.config/nextest.toml"
    chmod +x "$dir/scripts/verify.sh"
    # Preflight: fail loudly if verify.sh's TRANSITIVE source closure has a lib
    # that was not copied to the fixture. Without this check a new source line
    # (direct or transitive-under-an-already-copied-lib) would be silently
    # swallowed by the 2>/dev/null on the --print-plan invocations, surfacing
    # only as an opaque all-plan-non-empty sanity failure. Shared helper
    # (task #5154) — see tests/infra/copy_list_preflight_lib.sh for the parser
    # grammar and the transitive-closure rationale (generalizes the direct-only
    # grep this block used to run inline).
    assert_source_closure_copied "$REPO_ROOT/scripts" "$dir/scripts" verify.sh || return 1
    git -C "$dir" init -q
    git -C "$dir" config user.email "test@test.com"
    git -C "$dir" config user.name "Test"
    printf -v "$_var" '%s' "$dir"
}

# plan_for <scope> <file...> — stage the given (new) files in the fixture, emit
# the verify.sh plan for `all --scope <scope> --include-infra`, then unstage and
# delete them. Output is captured into the global PLAN_OUT.
#
# Uses capture_print_plan for retry-on-incomplete-capture defense-in-depth
# (task #4708): up to REIFY_PLAN_CAPTURE_RETRIES attempts (default 3) until
# plan_capture_complete certifies both structural markers are present.
# Calls with `|| true` so exhaustion surfaces as a failed assertion rather
# than aborting the suite via set -euo pipefail.
PLAN_OUT=""
plan_for() {
    _require_fixture FIX 'make_fixture FIX' || return 1
    local scope="$1"; shift
    local f
    for f in "$@"; do
        mkdir -p "$FIX/$(dirname "$f")"
        printf 'x\n' > "$FIX/$f"
        git -C "$FIX" add "$f"
    done
    capture_print_plan PLAN_OUT "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
        bash -c 'cd "$1" && exec bash scripts/verify.sh all --profile debug --scope "$2" --include-infra --print-plan' \
        _ "$FIX" "$scope" || true
    git -C "$FIX" reset -q -- . 2>/dev/null || true
    for f in "$@"; do rm -f "$FIX/$f"; done
}

# plan_for_staged_role <role> <file...> — plan_for staged with DF_VERIFY_ROLE
# set to <role> for that one call. It delegates, so plan_for stays the only
# copy of the stage/capture/unstage steps; the fixture check is repeated
# because _require_fixture names the helper it was called from.
plan_for_staged_role() {
    _require_fixture FIX 'make_fixture FIX' || return 1
    local role="$1"; shift
    DF_VERIFY_ROLE="$role" plan_for staged "$@"
}

# Convenience predicates over PLAN_OUT.
# Fork-free: delegate to plan_match ([[ =~ ]]) — eliminates the pipe-to-grep
# EINTR surface that caused B9-default spurious failures under load (task #4708,
# esc-4574-42).
plan_has()    { plan_match "$PLAN_OUT" "$1"; }
plan_lacks()  { ! plan_match "$PLAN_OUT" "$1"; }
plan_cmdcount() { plan_count_noncomment_lines "$PLAN_OUT"; }

# Negative assertion helper (assert() only checks for success rc, and a
# `bash -c '! ...'` subshell cannot see sourced shell functions). Mirrors the
# one in tests/infra/test_plan_capture_lib.sh. Used by the axis-aware
# narrowing assertions below (#6391).
refute() { ! "$@"; }

# plan_for_staged_rename <src> <dst> — stage a rename in FIX_PGR, capture the
# plan for --scope staged, then restore the index and worktree.
plan_for_staged_rename() {
    _require_fixture FIX_PGR 'make_fixture FIX_PGR' || return 1
    git -C "$FIX_PGR" mv "$1" "$2"
    capture_print_plan PLAN_OUT "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
        bash -c 'cd "$1" && exec bash scripts/verify.sh all --profile debug --scope staged --include-infra --print-plan' \
        _ "$FIX_PGR" || true
    git -C "$FIX_PGR" reset -q --hard HEAD
}

# The fixture-LEAF pattern, named like its sibling _PG_DIR_PAT below so the two
# halves read as one convention.
_PG_FIX_PAT='tests/prd-gate/fixtures/[A-Za-z0-9_.-]+\.ri'
# The SINGLE derivation that both the real-repo run below and the synthetic
# self-tests go through: full matched LINES in, sorted-unique fixture paths out.
# `-o` lives here rather than on `git grep` so the helper still sees whole
# lines — the self-tests therefore exercise the production pipeline instead of
# restating it, and the reviewed-marker filter has somewhere to stand.
# That filter runs FIRST, before `-o` projects the line away. Its literal is the
# EXACT `pg-drift:allow`: a shortened `pg-drift` would also swallow half (b)'s
# reviewed `pg-drift-dir:allow` walks (pinned by the cross-suppression self-test
# below). Callers keep the `|| true` the surrounding code already uses — under
# `set -euo pipefail` a `grep` that suppresses every line exits 1, which is now
# a legitimate outcome rather than a fault.
_pg_derive() { grep -v 'pg-drift:allow' | grep -o -E "$_PG_FIX_PAT" | sort -u; }

# make_branch_fixture VARNAME — like make_fixture but also commits the
# scripts on a branch named exactly `main` so `git merge-base main HEAD`
# can resolve inside the fixture.
make_branch_fixture() {
    local _var="$1" dir
    dir="$(mktemp -d)" || return 1
    _TMPDIRS+=("$dir")
    mkdir -p "$dir/scripts"
    cp "$REPO_ROOT/scripts/verify.sh" "$dir/scripts/verify.sh"
    cp "$REPO_ROOT/scripts/occt-scope-lib.sh" "$dir/scripts/occt-scope-lib.sh"
    cp "$REPO_ROOT/scripts/reify_path_attribution.py" "$dir/scripts/reify_path_attribution.py"
    cp "$REPO_ROOT/scripts/occt-touching-crates.txt" "$dir/scripts/occt-touching-crates.txt"
    cp "$REPO_ROOT/scripts/release-scope-lib.sh" "$dir/scripts/release-scope-lib.sh"
    cp "$REPO_ROOT/scripts/release-sensitive-crates.txt" "$dir/scripts/release-sensitive-crates.txt"
    cp "$REPO_ROOT/scripts/affected-crates-lib.sh" "$dir/scripts/affected-crates-lib.sh"
    cp "$REPO_ROOT/scripts/lib_test_semaphore.sh" "$dir/scripts/lib_test_semaphore.sh"
    cp "$REPO_ROOT/scripts/lib_slot_acquire.sh" "$dir/scripts/lib_slot_acquire.sh"
    cp "$REPO_ROOT/scripts/lib_event_log.sh"    "$dir/scripts/lib_event_log.sh"
    cp "$REPO_ROOT/scripts/lib_clock_stop.sh"   "$dir/scripts/lib_clock_stop.sh"
    cp "$REPO_ROOT/scripts/cpu-admit.sh" "$dir/scripts/cpu-admit.sh"
    cp "$REPO_ROOT/scripts/lib_proc_reaper.sh" "$dir/scripts/lib_proc_reaper.sh"
    cp "$REPO_ROOT/scripts/lib_git_env_scrub.sh" "$dir/scripts/lib_git_env_scrub.sh"
    cp "$REPO_ROOT/scripts/lib_main_checkout.sh" "$dir/scripts/lib_main_checkout.sh"
    cp "$REPO_ROOT/scripts/gen-nextest-config.sh" "$dir/scripts/gen-nextest-config.sh"
    cp "$REPO_ROOT/scripts/heavy-test-filter-lib.sh" "$dir/scripts/heavy-test-filter-lib.sh"
    cp "$REPO_ROOT/scripts/verify-pipeline-infra-tests.txt" "$dir/scripts/verify-pipeline-infra-tests.txt"
    mkdir -p "$dir/.config"
    cp "$REPO_ROOT/.config/nextest.toml" "$dir/.config/nextest.toml"
    chmod +x "$dir/scripts/verify.sh"
    # Preflight: fail loudly if verify.sh's TRANSITIVE source closure has a lib
    # that was not copied to the fixture. Without this check a new source line
    # (direct or transitive-under-an-already-copied-lib) would be silently
    # swallowed by the 2>/dev/null on the --print-plan invocations, surfacing
    # only as an opaque all-plan-non-empty sanity failure. Shared helper
    # (task #5154) — see tests/infra/copy_list_preflight_lib.sh for the parser
    # grammar and the transitive-closure rationale (generalizes the direct-only
    # grep this block used to run inline).
    assert_source_closure_copied "$REPO_ROOT/scripts" "$dir/scripts" verify.sh || return 1
    git -C "$dir" init -q
    git -C "$dir" config user.email "test@test.com"
    git -C "$dir" config user.name "Test"
    git -C "$dir" add scripts
    git -C "$dir" commit -q -m "base"
    git -C "$dir" branch -M main
    printf -v "$_var" '%s' "$dir"
}

# plan_for_branch <file...> — checkout a task-branch off main, commit the
# given (new) files, capture verify.sh --scope branch --print-plan output
# into PLAN_OUT, then restore main and delete the branch.
plan_for_branch() {
    _require_fixture FIX_B 'make_branch_fixture FIX_B' || return 1
    local f
    git -C "$FIX_B" checkout -q -b task-branch
    for f in "$@"; do
        mkdir -p "$FIX_B/$(dirname "$f")"
        printf 'x\n' > "$FIX_B/$f"
        git -C "$FIX_B" add "$f"
    done
    git -C "$FIX_B" commit -q -m "task changes"
    PLAN_OUT="$(cd "$FIX_B" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
    git -C "$FIX_B" checkout -q main
    git -C "$FIX_B" branch -q -D task-branch
    for f in "$@"; do rm -f "$FIX_B/$f"; done
}

# plan_for_branch_env <env-assignment> <file...> — plan_for_branch with ONE
# extra environment variable exported into the --print-plan child.
#
# WHY it exists: the throwaway fixture repo has no cargo workspace, so
# `cargo metadata` always fails there and affected_crates() always returns the
# ALL sentinel. Any scenario whose assertion depends on the SHAPE of
# AFFECTED_CLOSURE (a real crate list that does or does not contain reify-gui)
# must therefore drive it hermetically via REIFY_AFFECTED_CRATES_OVERRIDE —
# the same knob, for the same reason, as tests/infra/test_scope_boundary.sh's
# B4P2 captures.
#
# <env-assignment> is a single `NAME=value` word handed VERBATIM to env(1) as
# one argv element, so a value containing spaces (a crate list) needs no
# quoting dance and no parsing here. Exactly one assignment: passing two would
# require word-splitting the argument, which a space-bearing value defeats.
# Pass "" for none (env with no assignment is a plain exec).
#
# Capture uses capture_print_plan rather than plan_for_branch's plain $( ),
# picking up the retry-on-incomplete-capture defense (task #4708) that the
# cited B4P2 idiom already uses.
plan_for_branch_env() {
    _require_fixture FIX_B 'make_branch_fixture FIX_B' || return 1
    local env_assignment="$1"; shift
    local f
    git -C "$FIX_B" checkout -q -b task-branch
    for f in "$@"; do
        mkdir -p "$FIX_B/$(dirname "$f")"
        printf 'x\n' > "$FIX_B/$f"
        git -C "$FIX_B" add "$f"
    done
    git -C "$FIX_B" commit -q -m "task changes"
    capture_print_plan PLAN_OUT "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
        bash -c 'cd "$1" && exec env ${2:+"$2"} bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null' \
        _ "$FIX_B" "$env_assignment" || true
    git -C "$FIX_B" checkout -q main
    git -C "$FIX_B" branch -q -D task-branch
    for f in "$@"; do rm -f "$FIX_B/$f"; done
}

# plan_for_branch_modify <file...> — checkout a fresh task-branch off
# FIX_MOD's main, grow (append to) the given already-seeded file(s) so each
# shows up as an `M`, not an `A`, in `git diff "$_MERGE_BASE"`, capture
# verify.sh --print-plan output into PLAN_OUT, then restore main and delete
# the branch (mirrors plan_for_branch's own teardown, above).
plan_for_branch_modify() {
    _require_fixture FIX_MOD 'make_branch_fixture FIX_MOD' || return 1
    local f
    git -C "$FIX_MOD" checkout -q -b task-branch
    for f in "$@"; do printf 'grown\n' >> "$FIX_MOD/$f"; done
    git -C "$FIX_MOD" commit -q -am "grow"          # M, not A, in `git diff <merge-base>`
    PLAN_OUT="$(cd "$FIX_MOD" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
    git -C "$FIX_MOD" checkout -q main
    git -C "$FIX_MOD" branch -q -D task-branch
}

# plan_for_branch_delete <file...> — like plan_for_branch_modify, but each already-seeded file shows up as a D.
plan_for_branch_delete() {
    _require_fixture FIX_MOD 'make_branch_fixture FIX_MOD' || return 1
    local f
    git -C "$FIX_MOD" checkout -q -b task-branch
    for f in "$@"; do git -C "$FIX_MOD" rm -q "$f"; done
    git -C "$FIX_MOD" commit -q -m "delete"
    PLAN_OUT="$(cd "$FIX_MOD" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
    git -C "$FIX_MOD" checkout -q main
    git -C "$FIX_MOD" branch -q -D task-branch
}

# plan_for_branch_rename <src> <dst> <root> <mod-line> — the actual
# rename-based consolidation absorb the A+M broadening exists for: checkout a
# fresh task-branch off FIX_MOD's main, `git mv` <src> to <dst> (git's
# default rename detection tags this R100 — verified empirically to be
# excluded by --diff-filter=AM, so the mv itself leaves no A/M trace), then
# append <mod-line> to <root> (the C1-required `#[path] mod` declaration) so
# the root shows up as an `M`. Capture PLAN_OUT, restore main, delete branch.
plan_for_branch_rename() {
    _require_fixture FIX_MOD 'make_branch_fixture FIX_MOD' || return 1
    local src="$1" dst="$2" root="$3" mod_line="$4"
    git -C "$FIX_MOD" checkout -q -b task-branch
    mkdir -p "$FIX_MOD/$(dirname "$dst")"
    git -C "$FIX_MOD" mv "$src" "$dst"
    printf '%s\n' "$mod_line" >> "$FIX_MOD/$root"
    git -C "$FIX_MOD" commit -q -am "rename absorb"
    PLAN_OUT="$(cd "$FIX_MOD" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
    git -C "$FIX_MOD" checkout -q main
    git -C "$FIX_MOD" branch -q -D task-branch
}

# plan_for_branch_narrowed <override> <file...>
# Like plan_for_branch but exports REIFY_AFFECTED_CRATES_OVERRIDE, and also
# captures the typecheck-action plan into PLAN_OUT_NARROW_TC.
PLAN_OUT_NARROW_TC=""
plan_for_branch_narrowed() {
    _require_fixture FIX_B 'make_branch_fixture FIX_B' || return 1
    local _override="$1"; shift
    local f
    git -C "$FIX_B" checkout -q -b task-branch
    for f in "$@"; do
        mkdir -p "$FIX_B/$(dirname "$f")"
        printf 'x\n' > "$FIX_B/$f"
        git -C "$FIX_B" add "$f"
    done
    git -C "$FIX_B" commit -q -m "task changes"
    PLAN_OUT="$(cd "$FIX_B" && REIFY_AFFECTED_CRATES_OVERRIDE="$_override" bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
    PLAN_OUT_NARROW_TC="$(cd "$FIX_B" && REIFY_AFFECTED_CRATES_OVERRIDE="$_override" bash scripts/verify.sh typecheck --profile debug --scope branch --print-plan 2>/dev/null)" || true
    git -C "$FIX_B" checkout -q main
    git -C "$FIX_B" branch -q -D task-branch
    for f in "$@"; do rm -f "$FIX_B/$f"; done
}

# plan_for_staged_narrowed <override> <file...>
# Like plan_for but exports REIFY_AFFECTED_CRATES_OVERRIDE and passes --narrow.
# Captures PLAN_OUT (all action) and PLAN_OUT_NARROW_TC (typecheck action).
plan_for_staged_narrowed() {
    _require_fixture FIX 'make_fixture FIX' || return 1
    local _override="$1"; shift
    local f
    for f in "$@"; do
        mkdir -p "$FIX/$(dirname "$f")"
        printf 'x\n' > "$FIX/$f"
        git -C "$FIX" add "$f"
    done
    PLAN_OUT="$(cd "$FIX" && REIFY_AFFECTED_CRATES_OVERRIDE="$_override" bash scripts/verify.sh all --profile debug --scope staged --narrow --include-infra --print-plan 2>/dev/null)" || true
    PLAN_OUT_NARROW_TC="$(cd "$FIX" && REIFY_AFFECTED_CRATES_OVERRIDE="$_override" bash scripts/verify.sh typecheck --profile debug --scope staged --narrow --print-plan 2>/dev/null)" || true
    git -C "$FIX" reset -q -- . 2>/dev/null || true
    for f in "$@"; do rm -f "$FIX/$f"; done
}

# plan_for_vs_change — on a fresh task-branch, APPEND a harmless comment line
# to the fixture's scripts/verify.sh (NEVER overwrite — it is the SUT), commit,
# then capture the plan WITHOUT --include-infra (the real task-verify path).
# Restores main and deletes the branch when done.
plan_for_vs_change() {
    _require_fixture FIX_VS 'make_branch_fixture FIX_VS' || return 1
    git -C "$FIX_VS" checkout -q -b task-branch
    echo "# task-4523 verify.sh-change simulation sentinel" >> "$FIX_VS/scripts/verify.sh"
    git -C "$FIX_VS" add scripts/verify.sh
    git -C "$FIX_VS" commit -q -m "task changes"
    PLAN_OUT="$(cd "$FIX_VS" && bash scripts/verify.sh all --profile debug --scope branch --print-plan 2>/dev/null)" || true
    git -C "$FIX_VS" checkout -q main
    git -C "$FIX_VS" branch -q -D task-branch
}

# plan_for_vs_change_incl — like plan_for_vs_change but passes --include-infra.
# Reuses FIX_VS (restored to main by plan_for_vs_change above).
plan_for_vs_change_incl() {
    _require_fixture FIX_VS 'make_branch_fixture FIX_VS' || return 1
    git -C "$FIX_VS" checkout -q -b task-branch
    echo "# task-4523 verify.sh-change simulation sentinel (incl)" >> "$FIX_VS/scripts/verify.sh"
    git -C "$FIX_VS" add scripts/verify.sh
    git -C "$FIX_VS" commit -q -m "task changes"
    PLAN_OUT="$(cd "$FIX_VS" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
    git -C "$FIX_VS" checkout -q main
    git -C "$FIX_VS" branch -q -D task-branch
}

# plan_for_vs_map_append <fixture-relpath> — on a fresh task-branch off
# FIX_VS, append a sentinel comment to an EXISTING fixture file (already
# copied in by make_branch_fixture), commit, and capture the selective
# (no --include-infra) plan into PLAN_OUT. Mirrors plan_for_vs_change.
plan_for_vs_map_append() {
    _require_fixture FIX_VS 'make_branch_fixture FIX_VS' || return 1
    local _f="$1"
    git -C "$FIX_VS" checkout -q -b task-branch
    echo "# task-5125 map-coverage sentinel" >> "$FIX_VS/$_f"
    git -C "$FIX_VS" add "$_f"
    git -C "$FIX_VS" commit -q -m "task changes"
    PLAN_OUT="$(cd "$FIX_VS" && bash scripts/verify.sh all --profile debug --scope branch --print-plan 2>/dev/null)" || true
    git -C "$FIX_VS" checkout -q main
    git -C "$FIX_VS" branch -q -D task-branch
}

# plan_for_vs_map_new <fixture-relpath> — on a fresh task-branch off FIX_VS,
# CREATE a new file at a mapped path (not present in the fixture), commit,
# and capture the selective (no --include-infra) plan into PLAN_OUT.
plan_for_vs_map_new() {
    _require_fixture FIX_VS 'make_branch_fixture FIX_VS' || return 1
    local _f="$1"
    git -C "$FIX_VS" checkout -q -b task-branch
    mkdir -p "$FIX_VS/$(dirname "$_f")"
    printf 'x\n' > "$FIX_VS/$_f"
    git -C "$FIX_VS" add "$_f"
    git -C "$FIX_VS" commit -q -m "task changes"
    PLAN_OUT="$(cd "$FIX_VS" && bash scripts/verify.sh all --profile debug --scope branch --print-plan 2>/dev/null)" || true
    git -C "$FIX_VS" checkout -q main
    git -C "$FIX_VS" branch -q -D task-branch
}

# verify_pipeline_map_globs_resolve — print each scripts/verify-pipeline-infra-tests.txt
# glob that expands to zero tests/infra files; return 1 if there is any.
verify_pipeline_map_globs_resolve() {
    local _map="$REPO_ROOT/scripts/verify-pipeline-infra-tests.txt"
    local _line _artifact _glob _f _match _bad=""
    while IFS= read -r _line || [ -n "$_line" ]; do
        case "$_line" in
            ''|'#'*) continue ;;
        esac
        read -r _artifact _glob <<< "$_line"
        [ -n "$_glob" ] || continue
        _match=0
        for _f in "$REPO_ROOT"/$_glob; do
            [ -f "$_f" ] || continue
            _match=1
        done
        [ "$_match" -eq 1 ] || _bad="${_bad}${_artifact} -> ${_glob}"$'\n'
    done < "$_map"
    if [ -n "$_bad" ]; then
        printf 'glob(s) with zero matching tests/infra files:\n%s' "$_bad"
        return 1
    fi
    return 0
}

# plan_for_noinfra <scope> <file...> — like plan_for but invokes the `test`
# action WITHOUT --include-infra, so the selective infra pole at
# verify.sh:1272 (gated on DO_TEST=1 && SELECTED_INFRA_GLOBS!="" &&
# INCLUDE_INFRA=0) is NOT suppressed by the wholesale --include-infra path.
plan_for_noinfra() {
    _require_fixture FIX 'make_fixture FIX' || return 1
    local scope="$1"; shift
    local f
    for f in "$@"; do
        mkdir -p "$FIX/$(dirname "$f")"
        printf 'x\n' > "$FIX/$f"
        git -C "$FIX" add "$f"
    done
    capture_print_plan PLAN_OUT "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
        bash -c 'cd "$1" && exec bash scripts/verify.sh test --profile debug --scope "$2" --print-plan' \
        _ "$FIX" "$scope" || true
    git -C "$FIX" reset -q -- . 2>/dev/null || true
    for f in "$@"; do rm -f "$FIX/$f"; done
}

# plan_for_gec_rename <src> <dst> — stage a rename in FIX_GECR, capture the
# plan for --scope staged, then restore the index and worktree. Mirrors
# plan_for_staged_rename above.
plan_for_gec_rename() {
    _require_fixture FIX_GECR 'make_fixture FIX_GECR' || return 1
    git -C "$FIX_GECR" mv "$1" "$2"
    capture_print_plan PLAN_OUT "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
        bash -c 'cd "$1" && exec bash scripts/verify.sh all --profile debug --scope staged --include-infra --print-plan' \
        _ "$FIX_GECR" || true
    git -C "$FIX_GECR" reset -q --hard HEAD
}

# _check_scope_header <pattern> — plan_has <pattern>, but first echoes the
# header line so a FAIL reports the classification it actually saw rather than
# just "no match".
_check_scope_header() {
    printf '%s\n' "$PLAN_OUT" | grep -E '^# scope decision' || echo "(no scope-decision line in PLAN_OUT)"
    plan_has "$1"
}

# make_rename_diff_fail_shim — build the GV-FAILWIDE-* PATH shim: a git that
# fails ONLY the exact --diff-filter=R argument (recording each firing in
# $_FW_FIRED) and execs the real git otherwise. Sets _FW_SHIM_DIR, _FW_FIRED
# and _FW_ERR.
make_rename_diff_fail_shim() {
    _FW_SHIM_DIR="$(mktemp -d)" || return 1
    _TMPDIRS+=("$_FW_SHIM_DIR")
    _FW_FIRED="$_FW_SHIM_DIR/fired"
    _FW_ERR="$_FW_SHIM_DIR/stderr.log"
    cat > "$_FW_SHIM_DIR/git" << STUB_EOF
#!/usr/bin/env bash
for arg in "\$@"; do
    if [ "\$arg" = "--diff-filter=R" ]; then
        echo "\$*" >> "$_FW_FIRED"
        echo "git: simulated rename-source diff failure" >&2
        exit 3
    fi
done
exec $(command -v git) "\$@"
STUB_EOF
    chmod +x "$_FW_SHIM_DIR/git"
}

# _plan_for_staged_shimmed <file...> — plan_for's stage/capture/unstage body
# with the shim first on PATH and stderr diverted to $_FW_ERR. It cannot just
# BE plan_for: the C5 WARNING this family asserts on is written to fd 2, which
# plan_for leaves on the suite's own stderr. PATH is PREPENDED, never
# replaced, so grep/cut/sort stay resolvable inside verify.sh.
_plan_for_staged_shimmed() {
    _require_fixture FIX 'make_fixture FIX' || return 1
    _require_fixture _FW_SHIM_DIR make_rename_diff_fail_shim || return 1
    local f
    for f in "$@"; do
        mkdir -p "$FIX/$(dirname "$f")"
        printf 'x\n' > "$FIX/$f"
        git -C "$FIX" add "$f"
    done
    capture_print_plan PLAN_OUT "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
        bash -c 'cd "$1" && exec env PATH="$2:$PATH" bash scripts/verify.sh all --profile debug --scope staged --include-infra --print-plan 2>"$3"' \
        _ "$FIX" "$_FW_SHIM_DIR" "$_FW_ERR" || true
    git -C "$FIX" reset -q -- . 2>/dev/null || true
    for f in "$@"; do rm -f "$FIX/$f"; done
}

# Source mode stops here (contract: tests/infra/test_verify_scope_source_mode.py).
if [ "${BASH_SOURCE[0]}" != "$0" ]; then return 0; fi

trap cleanup EXIT

echo "=== verify.sh scope picker tests ==="

FIX=""
make_fixture FIX

# ---------------------------------------------------------------------------
# Scenario 1: docs/markdown/yaml only -> nothing heavy
#
# "Nothing heavy" is about CLASSIFICATION (RUN_RUST/RUN_GUI/RUN_OCCT_GATE), and
# that is what this scenario owns. Since task #7831 the staged docs case is no
# longer a ZERO-command plan: select_cited_test_path_gate and, since task #7797,
# select_canonical_config_path_gate each emit one cheap selective-infra leaf for
# any staged change whatever its extension, which is the whole point of those
# gates (see the CT-* and CANON-* families below, which own those signals). The
# count is pinned at exactly two so a future re-escalation of the docs arm still
# reds here.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario 1: docs/*.md + *.yaml only -> no Rust, no GUI ---"
plan_for staged docs/note.md config/thing.yaml
assert "docs/yaml-only: scope decision RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "docs/yaml-only: exactly two command leaves — the cited-test-path and canonical-config-path gates (tasks #7831, #7797), nothing heavy" \
    test "$(plan_cmdcount)" -eq 2
assert "docs/yaml-only: one leaf IS tests/infra/test_cited_test_paths_resolve.sh" \
    plan_has 'tests/infra/test_cited_test_paths_resolve\.sh'
assert "docs/yaml-only: the other leaf IS tests/infra/test_orchestrator_config_canonical_path.sh" \
    plan_has 'tests/infra/test_orchestrator_config_canonical_path\.sh'

# ---------------------------------------------------------------------------
# Scenario PG-*: PRD-gate .ri fixture classification (task 5536).
#
# The /prd SOP lands a PRD's .md + .capability-manifest.yaml + its .ri probe
# fixtures directly on `main` in ONE commit, gated by hooks/pre-commit ->
# hooks/project-checks -> `verify.sh all --profile debug --scope staged
# --include-infra`. Before 5536 a `tests/prd-gate/fixtures/*.ri` path matched
# no case arm and fell to decide_scope's conservative `*)` catch-all, so a
# docs-landing commit that included fixtures escalated to a full workspace
# nextest run (measured RED baseline: RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1,
# 16 command leaves) — which is why both 2026-07-25 PRD sessions split their
# fixtures out into implementation tasks instead.
#
# PG-1's staged case is now THREE cheap leaves, not a zero-command plan — the
# PT-* family below (task 6817) owns the PTODO one (PT-1), the CT-* family
# (task #7831) owns the cited-test-path one (CT-1) and the CANON-* family
# (task #7797) owns the canonical-config-path one (CANON-1). None is a
# re-escalation: all are seconds-long hermetic bash, and the assertion that
# no cargo workspace pass appears is what pins that.
# PG-1b's branch case stays zero: task 5125's merge-tier-only PTODO stands
# for --scope branch, which PT-CTRL-BRANCH (beside PG-1b) pins. PG-2..PG-5
# are CONTROLS: green before AND after, they pin the carve-out as narrow and
# never-subtracting, so any later widening has to be a deliberate, reviewed
# act rather than a silent side effect. PG-1b lives with the branch-scope
# family below (its FIX_B fixture is not built until then).
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PG-1: docs + manifest + NEW prd-gate .ri fixture -> no heavy checks, THREE cheap leaves (tasks 6817, #7831, #7797) ---"
plan_for staged docs/prds/v0_6/foo.md docs/prds/v0_6/foo.capability-manifest.yaml \
    tests/prd-gate/fixtures/new_prd_fixture.ri
assert "PG-1/docs+fixture: scope decision RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "PG-1/docs+fixture: exactly three command leaves — the cheap PTODO, cited-test-path and canonical-config-path gates, not a re-escalation" \
    test "$(plan_cmdcount)" -eq 3
assert "PG-1/docs+fixture: hook still completes in seconds — no cargo nextest --workspace" \
    plan_lacks 'cargo (test|nextest run) --workspace'

echo ""
echo "--- Scenario PG-2: Rust-consumed prd-gate fixture -> stays conservative (control, green before AND after) ---"
# geometry_let_selector_consumer.ri is pushed into corpus_files() by
# crates/reify-eval/tests/harness_corpus_gates/eval_invariant_corpus_sweep.rs
# (no line number: the previous cite had already drifted, so a fresh one would
# only re-drift) — it is a runtime input to a compiled test target, so EDITING it
# must keep today's conservative classification even though ADDING an unrelated
# fixture is inert.
plan_for staged tests/prd-gate/fixtures/geometry_let_selector_consumer.ri
assert "PG-2/coupled fixture: scope decision RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 (read by eval_invariant_corpus_sweep.rs)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_OUT"

echo ""
echo "--- Scenario PG-3: tests/prd-gate/*.json (non-.ri) -> stays conservative (control) ---"
# The carve-out is tests/prd-gate/fixtures/*.ri, NOT tests/prd-gate/** —
# probe-set JSONs keep the catch-all classification. Widening later must be a
# deliberate act, which this control turns into an explicit test edit.
plan_for staged tests/prd-gate/corpus-probe-set.json
assert "PG-3/probe-set json: RUN_RUST=1 (carve-out is fixtures/*.ri, not tests/prd-gate/**)" \
    plan_has 'RUN_RUST=1'

echo ""
echo "--- Scenario PG-4: examples/**/*.ri -> stays conservative (control) ---"
# The carve-out is path-scoped, not extension-scoped: reify-eval's
# corpus_files() walks examples/ wholesale, so an examples .ri IS a Rust
# test input.
plan_for staged examples/foo/bar.ri
assert "PG-4/examples .ri: RUN_RUST=1 (examples/*.ri is in reify-eval's corpus sweep)" \
    plan_has 'RUN_RUST=1'

echo ""
echo "--- Scenario PG-5: crate change + NEW prd-gate fixture together -> RUN_RUST=1 (control: the arm never subtracts) ---"
# `rust` is a monotone OR accumulator (starts 0, only ever set to 1), so a
# mixed diff can never be masked by the new no-heavy arm.
plan_for staged crates/reify-doc/src/lib.rs tests/prd-gate/fixtures/new_prd_fixture.ri
assert "PG-5/mixed diff: RUN_RUST=1 (monotone accumulator — the fixture arm cannot subtract)" \
    plan_has 'RUN_RUST=1'

# ---------------------------------------------------------------------------
# Scenario PG-RENAME/PG-RENAME-b: the RENAME vector (task 5536 amendment).
#
# `git diff --name-only` prints only a rename's DESTINATION (measured here:
# `git mv a.ri b.ri` yields just `b.ri`, while --name-status shows
# `R100 a.ri b.ri`). So a bare destination-basename exclusion test would let
# `git mv <coupled>.ri <new>.ri` classify no-heavy — breaking the #[test] that
# opens the OLD literal path, on the one route (a hook-gated docs commit on
# `main`) that has no later gate. decide_scope recovers the source side of R
# entries under the carve-out directory; PG-RENAME pins that, PG-RENAME-b pins
# that the recovery does not over-escalate an ordinary uncoupled-fixture
# rename.
#
# Needs its own fixture: a rename requires the source to exist at HEAD, and
# plan_for's shared FIX is never committed to (every other staged scenario
# diffs an unborn HEAD, so seeding a commit there would leak this file into
# their diffs).
# ---------------------------------------------------------------------------
FIX_PGR=""
make_fixture FIX_PGR
mkdir -p "$FIX_PGR/tests/prd-gate/fixtures"
printf 'seed\n' > "$FIX_PGR/tests/prd-gate/fixtures/geometry_let_selector_consumer.ri"
printf 'seed\n' > "$FIX_PGR/tests/prd-gate/fixtures/uncoupled_probe.ri"
git -C "$FIX_PGR" add tests/prd-gate/fixtures/geometry_let_selector_consumer.ri \
                      tests/prd-gate/fixtures/uncoupled_probe.ri
git -C "$FIX_PGR" commit -q -m "seed PG-RENAME sources"

echo ""
echo "--- Scenario PG-RENAME: git mv of a Rust-consumed fixture -> RUN_RUST=1 (source side recovered from the R entry) ---"
plan_for_staged_rename tests/prd-gate/fixtures/geometry_let_selector_consumer.ri \
                       tests/prd-gate/fixtures/renamed_probe_v2.ri
assert "PG-RENAME: renaming a coupled fixture still classifies RUN_RUST=1 (destination basename alone would say no-heavy)" \
    plan_has 'RUN_RUST=1'

echo ""
echo "--- Scenario PG-RENAME-b: git mv of an UNCOUPLED fixture -> still no heavy checks (control: recovery does not over-escalate) ---"
plan_for_staged_rename tests/prd-gate/fixtures/uncoupled_probe.ri \
                       tests/prd-gate/fixtures/uncoupled_probe_v2.ri
assert "PG-RENAME-b: renaming an uncoupled fixture stays RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"

# ---------------------------------------------------------------------------
# Scenario PG-DRIFT: coupling drift guard (task 5536).
#
# CONTRACT (two halves, both derived from the real repo — never a restated
# list, so this guard cannot become a third copy of _RUST_COUPLED_RI_FIXTURES):
#
#  (a) PER-FIXTURE. Every tests/prd-gate/fixtures/<name>.ri path named by ANY
#      tracked *.rs must still classify RUN_RUST=1 — a fixture a compiled test
#      target reads must never be no-heavy, because a hook-gated docs commit on
#      `main` has no later gate to catch a bad edit to it. Adding such a
#      reference WITHOUT adding <name>.ri to verify.sh's
#      _RUST_COUPLED_RI_FIXTURES turns this RED. The pathspec is ALL *.rs, not
#      just crates/*.rs: gui/src-tauri is a compiled Rust target too (it hits
#      no fixture today — the derived set is identical either way — so the
#      widening costs nothing and closes the gap between the stated contract
#      and what is actually searched).
#
#  (b) DIRECTORY-LEVEL. verify.sh's arm rests on "nothing globs this
#      directory", which is what makes ADDING a fixture provably inert. A
#      corpus walker (`read_dir("…/tests/prd-gate/fixtures")`,
#      `fixtures_dir.join(name)`, `glob("…/fixtures/*.ri")`, a format!-built
#      path) names the DIRECTORY, never a `<name>.ri` leaf, so half (a) would
#      stay green while every newly added fixture silently became an ungated
#      Rust input. So: no tracked *.rs may name the directory with a
#      string-literal/format/glob terminator (`"`, `{`, `*`) where the leaf
#      should be. Prose that merely mentions the path (`/// see
#      tests/prd-gate/fixtures/foo.ri`) is untouched. Residual, stated
#      honestly: a path assembled from a non-literal constant is out of reach
#      of any grep. If this half fires, the fix is NOT to extend
#      _RUST_COUPLED_RI_FIXTURES — the carve-out's premise is void and the arm
#      itself has to be re-examined.
#
# Both halves are checked non-vacuously (a) and are BEHAVIOURAL where they can
# be — (a) stages the path and reads --print-plan rather than grepping
# verify.sh, so it survives any refactor of how the list is stored. (a) is
# deliberately comment-inclusive (a doc-comment mention counts): no
# code-vs-comment discrimination needed, and it always errs conservative.
#
#  (a) ESCAPE HATCH — `pg-drift:allow`, the leaf-level sibling of half (b)'s
#      `pg-drift-dir:allow` (task 6986). GRAMMAR: an inline
#      `pg-drift:allow — <reason>` ON THE MATCHED LINE drops that line from the
#      derived set; the reason is required.
#
#      WHY IT EXISTS. Erring conservative has one perverse case, and it is the
#      case BOTH real incidents were: documentation prose that NAMES a
#      genuinely UNCOUPLED fixture. Comment-inclusiveness makes that sentence
#      the only thing telling the checker a compiled target reads the file — so
#      the more carefully an author documents "nothing reads this", the more
#      likely they are to red the gate. #5540 reddened post-merge verify that
#      way while documenting solver_unification_tangent_silent_accept.ri; #5371
#      derived 13 paths against a 12-entry list at branch HEAD a6be4e30a7. The
#      marker is therefore usable on a line with NO reading test target at all,
#      which is exactly the point.
#
#      REMEDY ORDER when this half reds: FIRST decide whether a compiled target
#      really reads the fixture. If it does, add <name>.ri to verify.sh's
#      _RUST_COUPLED_RI_FIXTURES. If it does NOT, mark the line — do not add a
#      row that is FALSE, and do not reword the prose to avoid spelling the
#      path (the #5540/#5371 workaround, which degrades the documentation and
#      is invisible to anyone who has not read the incident).
#
#      GOTCHA: the marker must sit ON the matched line. One line above
#      suppresses nothing, because the filter drops matched LINES.
#
#      RESIDUAL, stated as honestly as (b) states its own: the filter drops the
#      WHOLE line, so a marked line that ALSO names a genuinely coupled fixture
#      would drop that one too. Accepted — the same granularity
#      `pg-drift-dir:allow` already has.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PG-DRIFT: every *.rs-referenced prd-gate fixture still classifies RUN_RUST=1 ---"
# _PG_FIX_PAT and its single derivation, _pg_derive, live in the helper block.
_PG_COUPLED="$(git -C "$REPO_ROOT" grep -h -E "$_PG_FIX_PAT" -- '*.rs' | _pg_derive || true)"
# Non-empty FIRST: a broken grep, a moved fixtures dir or a changed pathspec
# must fail loudly here instead of vacuously passing an empty loop.
assert "PG-DRIFT: derived coupled-fixture set is NON-EMPTY (guard is not vacuous)" \
    test -n "$_PG_COUPLED"
# INJECTION self-tests for the reviewed 'pg-drift:allow' escape hatch. All four
# drive synthetic lines through the SAME _pg_derive helper the real run above
# uses, so they can never drift from the production pipeline; they live in this
# '.sh' file while the pathspec is '*.rs', so they can never leak into the real
# derived set either — the same safety PG-DRIFT-DIR's self-tests below rely on.
# The worked example throughout is the case BOTH real incidents were:
# documentation prose asserting that a fixture is UNCOUPLED (#5540, #5371).
assert "PG-DRIFT: marker self-test — an UNMARKED prose mention IS still derived (the guard must keep biting: this is #5540's 19->20 and #5371's 12->13 delta)" \
    test "$(printf '%s\n' \
        '//! see tests/prd-gate/fixtures/pg_drift_marker_probe.ri for the silent-accept case' \
        | _pg_derive | wc -l || true)" -eq 1
assert "PG-DRIFT: marker self-test — the SAME line carrying an inline 'pg-drift:allow — <reason>' is NOT derived (reviewed prose about an uncoupled fixture must not force a FALSE _RUST_COUPLED_RI_FIXTURES row)" \
    test "$(printf '%s\n' \
        '//! tests/prd-gate/fixtures/pg_drift_marker_probe.ri (pg-drift:allow — reviewed: prose only, no compiled target reads it)' \
        | _pg_derive | wc -l || true)" -eq 0
assert "PG-DRIFT: marker self-test — a marker on the PRECEDING line suppresses NOTHING (the filter drops MATCHED lines, so the marker must ride on the matched line itself)" \
    test "$(printf '%s\n' \
        '//! pg-drift:allow — reviewed, see below' \
        '//! see tests/prd-gate/fixtures/pg_drift_marker_probe.ri' \
        | _pg_derive | wc -l || true)" -eq 1
assert "PG-DRIFT: marker self-test — the SIBLING 'pg-drift-dir:allow' does NOT cross-suppress half (a) (forces the filter literal to be the exact 'pg-drift:allow'; a shortened 'pg-drift' would silently mute every reviewed directory walk here too)" \
    test "$(printf '%s\n' \
        '//! tests/prd-gate/fixtures/pg_drift_marker_probe.ri // pg-drift-dir:allow — reviewed walk' \
        | _pg_derive | wc -l || true)" -eq 1
# The allow-marker must not become a blanket mute — the same obligation
# PG-DRIFT-DIR carries for its own marker below. Two assertions bound it.
#
# (A) LEDGER PIN. Count the reviewed mentions, so silently deleting the marked
# line (or its required reason) is itself a change this guard notices. The
# count comes from `| grep … | wc -l` on a PIPE, never from `git grep -c`,
# which prints `path:count` rather than a bare number.
_PG_ALLOWED_MENTIONS="$(git -C "$REPO_ROOT" grep -h -E "$_PG_FIX_PAT" -- '*.rs' \
    | grep 'pg-drift:allow' | wc -l || true)"
assert "PG-DRIFT: exactly nine reviewed 'pg-drift:allow' fixture mentions are expected in *.rs (tangent_operand_check_tests.rs's uncoupled-probe sentence, harness_ctor_conformance_survey/render.rs's two SYNTHETIC one.ri drift-render inputs, the two S-4 witness citations of getar_wildcard_headed_arg_silent.ri in overload.rs and result_combinator_resolution_tests.rs, task 8014, sweep_pose_guard_e2e.rs's pose-proxy citation of pnrg_envelope_sweep.ri, task 7248, generic_enum_pattern_binder_tests.rs's structure-param-row mirror of getar_bare_result_annotation_match_panics.ri, task 8013, direction_form_corpus_compile.rs's inline mirror of pnrg_envelope_spline.ri's nested rotate, task 9646, and flexure_e2e.rs's inline copy of dcr_material_dimension_correct.ri, task 6941); found $_PG_ALLOWED_MENTIONS" \
    test "$_PG_ALLOWED_MENTIONS" -eq 9
# (B) ABUSE SURFACE. The marker asserts "prose only — nothing compiled reads
# this", so every marked path must classify RUN_RUST=0 against verify.sh's REAL
# classifier. A marked basename that IS in _RUST_COUPLED_RI_FIXTURES would mean
# the marker is hiding a genuinely coupled fixture from the one guard that
# keeps that list honest, and a later deletion of the row would go unnoticed.
# The hatch is therefore unusable as a mute in EITHER direction: mark a truly
# coupled fixture and this reds; leave a stale row behind and this reds.
# Non-vacuity is supplied by (A) — it guarantees at least one marked line —
# so do NOT add a redundant `test -n` here.
_PG_MARKED="$(git -C "$REPO_ROOT" grep -h -E "$_PG_FIX_PAT" -- '*.rs' \
    | grep 'pg-drift:allow' | grep -o -E "$_PG_FIX_PAT" | sort -u || true)"
while IFS= read -r _pg_marked_path; do
    [ -n "$_pg_marked_path" ] || continue
    plan_for staged "$_pg_marked_path"
    assert "PG-DRIFT: $_pg_marked_path is 'pg-drift:allow'-marked -> RUN_RUST=0 (the marker says nothing compiled reads it; if that is false the marker is muting a real coupling, and if it is true the fixture must NOT be in verify.sh's _RUST_COUPLED_RI_FIXTURES)" \
        plan_has 'RUN_RUST=0'
done <<< "$_PG_MARKED"
while IFS= read -r _pg_path; do
    [ -n "$_pg_path" ] || continue
    plan_for staged "$_pg_path"
    assert "PG-DRIFT: $_pg_path -> RUN_RUST=1 (read by a compiled test target; must be in verify.sh's _RUST_COUPLED_RI_FIXTURES)" \
        plan_has 'RUN_RUST=1'
done <<< "$_PG_COUPLED"

echo ""
echo "--- Scenario PG-DRIFT-DIR: no tracked *.rs/*.ts walks the fixtures DIRECTORY unreviewed (the carve-out's load-bearing premise) ---"
# A directory-level use materializes the directory path and then appends the
# leaf separately, so the character where a `<name>.ri` leaf should be is a
# string terminator (`"` in Rust, `'` in TS), a format placeholder (`{` for
# Rust's format!, `$` for a TS template literal) or a glob (`*`).
# The class carries `'` as well as `"` because this now sweeps *.ts, where
# single-quoted string literals are the house style (task 6435).
_PG_DIR_PAT='tests/prd-gate/fixtures/?["'"'"'{*$]'
# A directory walk that has been REVIEWED and deliberately accepted carries a
# `pg-drift-dir:allow` marker on its own line, on the PTODO `ptodo:allow` model.
# The marker is required to name a reason, and the grep below drops only lines
# that carry it — so an unreviewed walk still goes RED.
_PG_DIRREF="$(git -C "$REPO_ROOT" grep -n -E "$_PG_DIR_PAT" -- '*.rs' '*.ts' \
    | grep -v 'pg-drift-dir:allow' || true)"
assert "PG-DRIFT-DIR: no *.rs/*.ts names the fixtures directory itself without a reviewed 'pg-drift-dir:allow' marker (an unreviewed walk voids 'adding a fixture is inert' — re-examine verify.sh's arm, do NOT just extend _RUST_COUPLED_RI_FIXTURES). Found: ${_PG_DIRREF:-none}" \
    test -z "$_PG_DIRREF"
# The allow-marker must not be a blanket mute: assert the ONE known reviewed
# walk is still present and still marked, so silently deleting the ledger (or
# the marker's reason) is itself a change this guard notices.
_PG_ALLOWED="$(git -C "$REPO_ROOT" grep -h -E "$_PG_DIR_PAT" -- '*.ts' | wc -l)"
assert "PG-DRIFT-DIR: exactly one reviewed *.ts directory walk is expected (the reifyGrammarCorpus ledger); found $_PG_ALLOWED" \
    test "$_PG_ALLOWED" -eq 1
# Non-vacuity for a MUST-BE-EMPTY assertion: an empty result is also exactly
# what a typo'd pattern or pathspec produces. Self-test the pattern against
# synthetic lines — the four directory-level idioms must match, and the two
# benign forms (a well-formed leaf reference, a prose mention) must not.
assert "PG-DRIFT-DIR: pattern self-test — all 7 directory-walk idioms match, Rust and TS (guard is not vacuous)" \
    test "$(printf '%s\n' \
        'let d = Path::new("tests/prd-gate/fixtures");' \
        'let p = base.join("../../tests/prd-gate/fixtures/");' \
        'let p = format!("{}/tests/prd-gate/fixtures/{}", root, name);' \
        'for e in glob("tests/prd-gate/fixtures/*.ri") {}' \
        "const CORPUS_ROOTS = ['examples', 'tests/prd-gate/fixtures'];" \
        "readdirSync(join(REPO_ROOT, 'tests/prd-gate/fixtures'))" \
        'const d = `${repoRoot}/tests/prd-gate/fixtures/${name}`;' \
        | grep -c -E "$_PG_DIR_PAT" || true)" -eq 7
assert "PG-DRIFT-DIR: pattern self-test — a <name>.ri leaf (Rust or TS) and a prose mention do NOT match (no nuisance RED)" \
    test "$(printf '%s\n' \
        'let p = root.join("../../tests/prd-gate/fixtures/geometry_let_selector_consumer.ri");' \
        '/// see tests/prd-gate/fixtures/stdlib_ns_mode_member.ri).' \
        "  'tests/prd-gate/fixtures/arrow_type.ri'," \
        '// the tests/prd-gate/fixtures directory holds probe data' \
        | grep -c -E "$_PG_DIR_PAT" || true)" -eq 0

echo ""
echo "--- Scenario PG-DRIFT-GUI: every EXPECTED_CLEAN-pinned prd-gate fixture classifies RUN_GUI=1 ---"
# The GUI grammar drift ledger (gui/src/__tests__/reifyGrammarCorpusLedger.test.ts)
# asserts that each path pinned in its JSON pin set
# (gui/src/__tests__/reifyGrammarCorpus.expected-clean.json) still parses with
# zero ERROR nodes. Editing a pinned fixture into an unparseable state
# regresses a committed signal, but the prd-gate arm leaves gui=0 for a
# fixture that is not RUST-coupled — so under
# --scope staged/branch the suite that reads it would never run, and on the
# hook-gated docs commit on `main` there is no later gate. verify.sh's
# _GUI_COUPLED_RI_FIXTURES closes that; this scenario is what keeps the list
# honest, exactly as PG-DRIFT does for the Rust side (task 6435).
_PG_GUI_JSON="$REPO_ROOT/gui/src/__tests__/reifyGrammarCorpus.expected-clean.json"
_PG_GUI_PINS="$(python3 -I -c '
import json, sys
path = sys.argv[1]
with open(path, encoding="utf-8") as f:
    pins = json.load(f)
if not isinstance(pins, list) or not all(isinstance(p, str) for p in pins):
    sys.exit(f"{path}: expected a JSON array of repo-relative path strings")
for p in pins:
    if p.startswith("tests/prd-gate/fixtures/") and p.endswith(".ri"):
        print(p)
' "$_PG_GUI_JSON" | sort -u || true)"
# Non-empty FIRST: a moved/renamed pin file or malformed JSON (python3 names it
# on stderr) must fail loudly here rather than pass an empty loop.
assert "PG-DRIFT-GUI: derived pin set from reifyGrammarCorpus.expected-clean.json is NON-EMPTY (guard is not vacuous)" \
    test -n "$_PG_GUI_PINS"
while IFS= read -r _pg_gui_path; do
    [ -n "$_pg_gui_path" ] || continue
    plan_for staged "$_pg_gui_path"
    assert "PG-DRIFT-GUI: $_pg_gui_path -> RUN_GUI=1 (pinned in reifyGrammarCorpus.expected-clean.json; must be in verify.sh's _GUI_COUPLED_RI_FIXTURES)" \
        plan_has 'RUN_GUI=1'
done <<< "$_PG_GUI_PINS"

# ---------------------------------------------------------------------------
# Scenario PT-*: cheap PTODO gate on the hook-gated --scope staged path
# (task 6817).
#
# PG-1 (above) pins that a staged, uncoupled tests/prd-gate/fixtures/*.ri
# keeps RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0 — task 5536's win. But
# hooks/pre-commit -> hooks/project-checks is the ONLY production caller of
# `--scope staged`, and until this task that classification produced a
# ZERO-command plan: `verify.sh all --profile debug --scope staged
# --include-infra --print-plan` on such a fixture emitted no command leaves
# at all ("nothing to verify (action=all scope=staged) — no commands in
# plan", measured on branch tip 9c1bed42a7). That gap is why 108d1d9226's
# phantom-tracking marker landed on `main` and reddened post-merge
# verification for every task until 9ebebcec22 reworded it: the PTODO ratchet
# (tests/infra/test_reify_audit_ptodo.sh) that would have caught it lives only
# in the MERGE-tier run_all.sh pool (task 5125), and a hook-gated main commit
# is not a merge.
#
# PT-1 is the user-observable signal: the hook-gated path
# must also run the cheap PTODO ratchet as its own selective-infra leaf,
# alongside — not instead of — 5536's no-heavy-checks classification.
# PT-1-vacuity guards the emitted loop's `[ -f "$_vt" ] || continue` from
# silently no-op'ing on a selected path that doesn't resolve (mirrors
# VS-coverage above).
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PT-1: staged uncoupled prd-gate .ri fixture -> cheap PTODO gate leaf emitted ---"
plan_for staged tests/prd-gate/fixtures/new_prd_fixture.ri
assert "PT-1: plan contains tests/infra/test_reify_audit_ptodo.sh selective leaf" \
    plan_has 'tests/infra/test_reify_audit_ptodo\.sh'
assert "PT-1: leaf runs through the selective-infra timeout+bash loop shape" \
    plan_has 'test_reify_audit_ptodo.*timeout.*bash'
assert "PT-1: scope decision RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0 unchanged (gate ADDED, not a re-escalation)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "PT-1: still no cargo test/nextest workspace pass (5536's win preserved)" \
    plan_lacks 'cargo (test|nextest run) --workspace'
assert "PT-1: still no cargo clippy (5536's win preserved)" \
    plan_lacks 'cargo clippy'

echo ""
echo "--- Scenario PT-1-vacuity: the selected ptodo gate path resolves in the repo (mirrors VS-coverage) ---"
assert "PT-1-vacuity: tests/infra/test_reify_audit_ptodo.sh exists (the emitted loop's [ -f ] guard would otherwise silently no-op)" \
    test -f "$REPO_ROOT/tests/infra/test_reify_audit_ptodo.sh"

# ---------------------------------------------------------------------------
# Scenario PT-DRIFT: the bash extension list in verify.sh's
# select_cheap_ptodo_gate is a DERIVED COPY of reify-audit's swept-extension
# set (crates/reify-audit/src/ptodo.rs::SWEPT_EXTENSIONS, the table
# is_swept_ext looks paths up in). This scenario
# re-derives the set from that table's SOURCE on every infra run and
# asserts every derived member fires the gate (same derive-from-source idiom
# as PG-DRIFT / PG-DRIFT-GUI above). This is ONE-DIRECTIONAL: it goes RED if
# is_swept_ext gains an extension verify.sh's list lacks, but nothing here
# asserts the reverse — verify.sh's list keeping an extension is_swept_ext
# later drops. That reverse direction is over-selection only (one extra
# ~3.4s leaf), never a coverage hole, so it is accepted rather than asserted.
#
# `docs/pt_probe.<ext>` is used because docs/* is a no-heavy-checks path arm
# for EVERY extension (Scenario 1 above), which isolates the extension rule
# from path classification: any gate leaf seen here can only come from
# select_cheap_ptodo_gate's own extension test.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PT-DRIFT: every is_swept_ext-derived extension fires the cheap PTODO gate under docs/* ---"
_PT_EXTS="$(sed -n '/^const SWEPT_EXTENSIONS/,/^];/p' "$REPO_ROOT/crates/reify-audit/src/ptodo.rs" \
    | grep -o '("\.[a-z]*",' | sed 's/("\.\([a-z]*\)",/\1/' | sort -u)" || true
# Non-empty FIRST: a renamed/reshaped SWEPT_EXTENSIONS or a broken sed range
# must fail loudly here rather than vacuously pass an empty loop (`|| true`
# above keeps an empty scrape from aborting the run under pipefail before
# this assert can name it).
assert "PT-DRIFT: derived swept-extension set is NON-EMPTY (guard is not vacuous)" \
    test -n "$_PT_EXTS"
while IFS= read -r _pt_ext; do
    [ -n "$_pt_ext" ] || continue
    plan_for staged "docs/pt_probe.$_pt_ext"
    assert "PT-DRIFT: docs/pt_probe.$_pt_ext -> cheap PTODO gate leaf emitted (is_swept_ext-derived extension)" \
        plan_has 'tests/infra/test_reify_audit_ptodo\.sh'
done <<< "$_PT_EXTS"

# ---------------------------------------------------------------------------
# Scenario PT-CASE: pins the bash `${_f,,}` case-fold in select_cheap_ptodo_gate
# against is_swept_ext's `path.to_lowercase()` — an uppercase extension must
# still fire the gate.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PT-CASE: staged uppercase .RI still fires the cheap PTODO gate (case-fold parity with is_swept_ext) ---"
plan_for staged tests/prd-gate/fixtures/Probe.RI
assert "PT-CASE: plan contains tests/infra/test_reify_audit_ptodo.sh (case-insensitive match)" \
    plan_has 'tests/infra/test_reify_audit_ptodo\.sh'

# ---------------------------------------------------------------------------
# Scenario PT-CTRL-DOCS: fence re-asserting Scenario 1's shape under the new
# rule — a genuinely non-swept docs landing must not gain the PTODO leaf.
# Control for the PTODO half.
#
# The COUNT half moved with tasks #7831 and #7797: select_cited_test_path_gate
# and select_canonical_config_path_gate fire on any staged change, so this plan
# now carries exactly two leaves — and pinning them as those two is what keeps
# this a control for the PTODO extension rule rather than a bare count that any
# future leaf would satisfy.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PT-CTRL-DOCS: non-swept docs/*.md + *.yaml gains NO PTODO leaf (control, green before AND after) ---"
plan_for staged docs/note.md config/thing.yaml
assert "PT-CTRL-DOCS: plan lacks the cheap PTODO gate leaf (neither extension is reify-audit-swept)" \
    plan_lacks 'tests/infra/test_reify_audit_ptodo\.sh'
assert "PT-CTRL-DOCS: exactly two command leaves, the cited-test-path and canonical-config-path gates (5536's no-heavy-checks win is preserved)" \
    test "$(plan_cmdcount)" -eq 2
assert "PT-CTRL-DOCS: one leaf is tests/infra/test_cited_test_paths_resolve.sh, not a re-escalation" \
    plan_has 'tests/infra/test_cited_test_paths_resolve\.sh'
assert "PT-CTRL-DOCS: the other leaf is tests/infra/test_orchestrator_config_canonical_path.sh, not a re-escalation" \
    plan_has 'tests/infra/test_orchestrator_config_canonical_path\.sh'

# ---------------------------------------------------------------------------
# Scenarios PT-RATCHET-*: the EMITTER half of REIFY_PTODO_RATCHET_REQUIRED
# (task 7006).
#
# The cheap gate PT-1 pins can still exit GREEN with the ratchet unrun. On the
# hook-gated --scope staged path REIFY_AUDIT_NO_COLD_BUILD is deliberately
# unset, so reify_audit_guard degrades to mode=rebuild; when that rebuild is a
# no-op against an on-disk mtime older than the last crates/reify-audit commit
# the guard returns 125 with the binary still executable, and
# test_reify_audit_ptodo.sh sets RATCHET_SKIP=1 — dropping scenarios (a)+(b),
# the fingerprint ratchet this selector exists to run, while the surviving
# (c)-(g) hard gate (High-severity only, where phantom-tracking is MEDIUM)
# still exits 0. The leaf therefore carries REIFY_PTODO_RATCHET_REQUIRED=1,
# under which that file refuses instead of skipping.
#
# A .py path is used because it is BOTH is_swept_ext-swept (so
# select_cheap_ptodo_gate fires) AND has a row in
# scripts/verify-pipeline-infra-tests.txt (so select_infra_tests emits a
# SECOND, sibling selective-infra leaf into the same plan). One capture
# therefore carries both the armed leaf and an un-armed sibling, which is what
# makes PT-RATCHET-SCOPE non-vacuous by construction.
#
# Each scenario extracts its leaf and asserts NON-EMPTINESS FIRST (the _E_LEAF
# idiom from test_infra_git_env_isolation.sh Section E): a capture that
# produced no leaf must fail loudly rather than pass a content pin by accident.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PT-RATCHET-REQ: staged swept .py -> ptodo gate leaf carries REIFY_PTODO_RATCHET_REQUIRED=1 ---"
plan_for staged scripts/prd-capability-check.py
# `|| true`: under `set -euo pipefail` a no-match grep would abort the suite
# before the vacuity assertion below could report the empty capture.
_PT_REQ_LEAF="$(printf '%s\n' "$PLAN_OUT" | grep 'test_reify_audit_ptodo\.sh' | head -1)" || true
assert "PT-RATCHET-REQ-vacuity: a ptodo gate leaf was captured (content pins below are not vacuous)" \
    test -n "$_PT_REQ_LEAF"
assert "PT-RATCHET-REQ: the ptodo gate leaf carries REIFY_PTODO_RATCHET_REQUIRED=1 (a skipped ratchet is a hard failure on the main-landing gate)" \
    bash -c 'printf "%s\n" "$1" | grep -qF "REIFY_PTODO_RATCHET_REQUIRED=1"' _ "$_PT_REQ_LEAF"

echo ""
echo "--- Scenario PT-RATCHET-SCOPE: the knob is PER-LEAF, not ambient across selected infra tests ---"
# Same capture as PT-RATCHET-REQ. The sibling leaf comes from the .py path's
# verify-pipeline-infra-tests.txt row, so both leaves exist in ONE plan and the
# contrast cannot be an artifact of two different runs. This is the assertion
# that stops a future edit from exporting the knob ahead of the emission loop,
# which would arm it for EVERY selected infra test — the ambient-leak failure
# the REIFY_INFRA_SUITE_ACTIVE rationale at verify.sh's emission site argues
# against.
_PT_SIB_LEAF="$(printf '%s\n' "$PLAN_OUT" | grep 'test_prd_capability_check' | head -1)" || true
assert "PT-RATCHET-SCOPE-vacuity: the sibling selective-infra leaf was captured (the .py infra-map row fired)" \
    test -n "$_PT_SIB_LEAF"
assert "PT-RATCHET-SCOPE: the sibling leaf does NOT carry REIFY_PTODO_RATCHET_REQUIRED (per-leaf, not exported across the loop)" \
    bash -c '! printf "%s\n" "$1" | grep -qF "REIFY_PTODO_RATCHET_REQUIRED"' _ "$_PT_SIB_LEAF"

echo ""
echo "--- Scenario PT-RATCHET-DRIFT: the emitted knob name is the one the reader honours ---"
# The knob is a contract split across two files pinned by two DIFFERENT tests:
# this one pins what verify.sh emits, test_reify_audit_ptodo_budget_skip.sh
# pins what tests/infra/test_reify_audit_ptodo.sh honours. A rename touching
# only one side leaves BOTH green while the staged gate silently stops
# requiring the ratchet — the same silent-hole class task 7006 exists to
# close, one level up. So derive the name from the emitted leaf rather than
# hand-writing it here, exactly as PT-DRIFT above re-derives the swept-extension
# set from is_swept_ext's source.
#
# The pin matches the READER FORM `${NAME:-`, not a bare mention of the name.
# That file names the knob several times in prose (its header floor block, the
# enforcement point's own comment, the refusal diagnostic), so a bare `grep -q
# "$_PT_REQ_VAR"` is satisfied by a COMMENT — a rename that moved the `if` but
# left any stale mention behind would keep this green while the emitter and the
# reader had silently diverged, which is precisely what this scenario exists to
# catch. Pinning the parameter expansion is not a wording pin: that file runs
# under `set -u`, where reading an unset knob without a `:-` default is a hard
# error, so the default form is structural rather than stylistic.
_PT_REQ_VAR="$(printf '%s\n' "$_PT_REQ_LEAF" | grep -o 'REIFY_[A-Z0-9_]*=' | head -1 | sed 's/=$//')" || true
assert "PT-RATCHET-DRIFT-vacuity: an env-assignment token was derived from the emitted leaf" \
    test -n "$_PT_REQ_VAR"
assert "PT-RATCHET-DRIFT: tests/infra/test_reify_audit_ptodo.sh READS the emitted knob name (\${$_PT_REQ_VAR:-...}), not merely mentions it" \
    bash -c 'grep -qF "\${$1:-" "$2/tests/infra/test_reify_audit_ptodo.sh"' _ "$_PT_REQ_VAR" "$REPO_ROOT"

# ---------------------------------------------------------------------------
# Scenarios CT-*: the cited-test-path gate on the hook-gated --scope staged
# path (task #7831).
#
# tests/infra/test_cited_test_paths_resolve.sh — prose naming a
# `crates/<crate>/tests/**/*.rs` file must name a path that still resolves —
# ran ONLY in the merge-tier run_all.sh pool. hooks/pre-commit ->
# hooks/project-checks runs `--scope staged` with DF_VERIFY_ROLE unset (so the
# role defaults to `task`), and a docs-only stage classifies inert
# (RUN_RUST=0) — both of the pool block's preconditions fail. That is a PATH
# ASYMMETRY, not merely latency: a writer whose only landing path is a
# hook-gated commit on `main` could mint content that passed its OWN gate and
# then failed the whole-tree gate for everybody else. Commit f7b607527e (an
# unattended nightly trickle) landed a stale citation at 03:20:36 having
# passed its own hook, and every merge for the next 8 hours failed on it.
#
# CT-1 is the user-observable signal, and it is deliberately posed on a
# NON-CODE stage (a docs/*.md plus a *.yaml): that is the exact shape that
# escaped, and it is precisely the shape select_cheap_ptodo_gate's extension
# filter is built NOT to fire on (PT-CTRL-DOCS above pins that contrast).
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario CT-1: staged docs/*.md + *.yaml (the f7b607527e shape) -> cited-test-path gate leaf emitted ---"
plan_for staged docs/nightly_note.md docs/legibility/ct_probe.yaml
assert "CT-1: plan contains the tests/infra/test_cited_test_paths_resolve.sh selective leaf" \
    plan_has 'tests/infra/test_cited_test_paths_resolve\.sh'
assert "CT-1: leaf runs through the selective-infra timeout+bash loop shape" \
    plan_has 'test_cited_test_paths_resolve.*timeout.*bash'
assert "CT-1: scope decision RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0 unchanged (gate ADDED, not a re-escalation)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "CT-1: no cargo test/nextest workspace pass (the gate is hermetic bash — 0.76s of scan inside an 11-18s leaf)" \
    plan_lacks 'cargo (test|nextest run) --workspace'
assert "CT-1: no cargo clippy" plan_lacks 'cargo clippy'

echo ""
echo "--- Scenario CT-1-vacuity: the selected gate path resolves in the repo (mirrors PT-1-vacuity) ---"
assert "CT-1-vacuity: tests/infra/test_cited_test_paths_resolve.sh exists (the emitted loop's [ -f ] guard would otherwise silently no-op)" \
    test -f "$REPO_ROOT/tests/infra/test_cited_test_paths_resolve.sh"

# ---------------------------------------------------------------------------
# Scenario CT-EXTLESS: the single cheapest assertion that kills the whole
# extension-filter class. A path with NO extension at all cannot be expressed
# by any `case "$_f" in *.md|*.yaml|…)` allowlist, so this one probe reds the
# moment someone adds one — whatever extensions they chose to include.
#
# hooks/project-checks is a real tracked extension-less path AND is itself a
# plausible carrier of a `crates/<c>/tests/<u>.rs` citation, so the probe is
# representative rather than synthetic.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario CT-EXTLESS: a staged EXTENSION-LESS file still fires the gate ---"
plan_for staged hooks/ct-probe-hook
assert "CT-EXTLESS: extension-less staged path still emits the cited-test-path gate leaf (no allowlist can match it)" \
    plan_has 'tests/infra/test_cited_test_paths_resolve\.sh'

# ---------------------------------------------------------------------------
# Scenario CT-CORPUS-DRIFT: the ANTI-ALLOWLIST ratchet — the analogue of
# PT-DRIFT, for a selector that deliberately has NO set to mirror.
#
# select_cheap_ptodo_gate sits earlier in verify.sh and DOES filter by
# extension, so the standing hazard is a reader who "helpfully" mirrors that
# filter into the trigger the staged gates share — most likely
# select_staged_whole_tree_gate, where CT-EXTLESS and CANON-EXTLESS both catch
# it. It would be a coverage hole, not an optimisation: the scan is
# extension-agnostic by construction, and says so —
# cited_test_path_citations in tests/infra/cited-test-path-lib.sh (cited by
# FUNCTION NAME, not line, since a line cite into another file re-rots on
# every edit to it), "NO EXTENSION FILTER. Extension-agnosticism is the
# ABSENCE of a filter, not an allowlist".
#
# So the extension set is RE-DERIVED from the live citation corpus on every
# infra run — the same derive-from-source idiom as PT-DRIFT and PDIAG-DRIFT —
# and every member must fire the gate. An allowlist added to the selector reds
# here on whichever extension it forgot; one that happened to cover today's
# whole corpus reds the day the corpus gains its next member. Unlike PT-DRIFT
# this is not one-directional-by-necessity: there is no reverse list to drift.
#
# Deriving through the lib rather than re-running its regex here is deliberate
# — a third copy of CITED_TEST_PATH_REGEX is exactly the drift this guard
# exists to prevent (SPOT).
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario CT-CORPUS-DRIFT: every extension the live citation corpus carries fires the gate ---"
# shellcheck source=tests/infra/cited-test-path-lib.sh
source "$SCRIPT_DIR/cited-test-path-lib.sh"
_CT_EXTS="$(cited_test_path_citations "$REPO_ROOT" \
    | cut -f1 \
    | sed -n 's/.*\.\([A-Za-z0-9]\{1,8\}\)$/\1/p' \
    | sort -u)"
# Non-empty FIRST: a renamed/reshaped cited_test_path_citations, or a scan
# that silently stopped matching, must fail loudly here rather than vacuously
# pass an empty loop (the PT-DRIFT idiom).
assert "CT-CORPUS-DRIFT: derived citation-corpus extension set is NON-EMPTY (guard is not vacuous)" \
    test -n "$_CT_EXTS"
while IFS= read -r _ct_ext; do
    [ -n "$_ct_ext" ] || continue
    # docs/* is a no-heavy-checks path arm for EVERY extension (Scenario 1),
    # which isolates the extension rule from path classification exactly as
    # PT-DRIFT's docs/pt_probe.<ext> does: a gate leaf seen here can only come
    # from select_staged_whole_tree_gate's own (absent) extension test.
    plan_for staged "docs/ct_probe.$_ct_ext"
    assert "CT-CORPUS-DRIFT: docs/ct_probe.$_ct_ext -> cited-test-path gate leaf emitted (corpus-derived extension)" \
        plan_has 'tests/infra/test_cited_test_paths_resolve\.sh'
done <<< "$_CT_EXTS"

# ---------------------------------------------------------------------------
# Scenario CT-MERGE-SUPPRESSED: exactly-once (INV-5). Under DF_VERIFY_ROLE=merge
# this file is run WHOLESALE by the run_all.sh pool, so the selective leaf must
# not also fire. Two independent mechanisms produce that — the merge role
# forces --scope all (contract C2), which empties CHANGED_FILES_RAW and makes
# the selector return early, and the selective emission block is itself
# role-suppressed — and this scenario pins the OUTCOME rather than either
# mechanism, so a refactor of either one still has to keep the leaf away.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario CT-MERGE-SUPPRESSED: DF_VERIFY_ROLE=merge emits NO selective cited-test-path leaf ---"
plan_for_staged_role merge docs/ct_merge_probe.md
assert "CT-MERGE-SUPPRESSED-vacuity: the merge-role plan was captured (the negative pin below is not vacuous)" \
    test -n "$PLAN_OUT"
assert "CT-MERGE-SUPPRESSED: no selective tests/infra/test_cited_test_paths_resolve.sh leaf (run_all.sh owns it wholesale there)" \
    plan_lacks 'test_cited_test_paths_resolve'

# ---------------------------------------------------------------------------
# Scenarios CANON-*: the canonical-config-path gate on the hook-gated --scope
# staged path (task #7797), the sibling of CT-* above.
#
# tests/infra/test_orchestrator_config_canonical_path.sh (task 5242) part (B)
# is a repo-wide absence invariant with no grandfather baseline: any tracked
# line naming the legacy top-level orchestrator config reds it. Everything
# still in charter gets landing-path parity (landing-contract §3 R3,
# docs/legibility/landing-contract.md), so a hook-gated commit on `main` must
# run it; CT-1 owns the shared rationale, and these scenarios pin only that
# this leaf rides the same trigger.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario CANON-1: staged plans/*.md + docs/legibility/*.yaml (the census-commit shape) -> canonical-config-path gate leaf emitted ---"
plan_for staged plans/canon_census_probe.md docs/legibility/canon_probe.yaml
assert "CANON-1: plan contains the tests/infra/test_orchestrator_config_canonical_path.sh selective leaf" \
    plan_has 'tests/infra/test_orchestrator_config_canonical_path\.sh'
assert "CANON-1: leaf runs through the selective-infra timeout+bash loop shape" \
    plan_has 'test_orchestrator_config_canonical_path.*timeout.*bash'
for canon_field in RUN_RUST RUN_GUI RUN_OCCT_GATE; do
    assert "CANON-1: scope decision keeps $canon_field at 0 (gate ADDED, not a re-escalation)" \
        test "$(plan_header_field "$PLAN_OUT" scope "$canon_field")" = 0
done
assert "CANON-1: no cargo test/nextest workspace pass (the gate is hermetic bash — no cargo, no npm)" \
    plan_lacks 'cargo (test|nextest run) --workspace'
assert "CANON-1: no cargo clippy" plan_lacks 'cargo clippy'

echo ""
echo "--- Scenario CANON-1-vacuity: the selected gate path resolves in the repo (mirrors CT-1-vacuity) ---"
assert "CANON-1-vacuity: tests/infra/test_orchestrator_config_canonical_path.sh exists (the emitted loop's [ -f ] guard would otherwise silently no-op)" \
    test -f "$REPO_ROOT/tests/infra/test_orchestrator_config_canonical_path.sh"

# CANON-CONFIG: dark-factory-orchestrator.yaml is classified inert (RUN_RUST=0)
# and its one infra-map row (knob parity) reads the verify_env block with awk,
# so on a hook-gated commit nothing parses it as YAML; part (A) of the gate does.
echo ""
echo "--- Scenario CANON-CONFIG: staged dark-factory-orchestrator.yaml alone (the part (A) subject) -> gate leaf emitted ---"
plan_for staged dark-factory-orchestrator.yaml
assert "CANON-CONFIG: staging the canonical config itself emits the canonical-config-path gate leaf" \
    plan_has 'tests/infra/test_orchestrator_config_canonical_path\.sh'

# CANON-EXTLESS: same single-probe kill of the extension-filter class as
# CT-EXTLESS — no `case` allowlist can match an extension-less path.
echo ""
echo "--- Scenario CANON-EXTLESS: a staged EXTENSION-LESS file still fires the gate ---"
plan_for staged hooks/canon-probe-hook
assert "CANON-EXTLESS: extension-less staged path still emits the canonical-config-path gate leaf (no allowlist can match it)" \
    plan_has 'tests/infra/test_orchestrator_config_canonical_path\.sh'

# CANON-MERGE-SUPPRESSED: exactly-once (INV-5), CT-MERGE-SUPPRESSED's twin —
# under DF_VERIFY_ROLE=merge run_all.sh runs this file wholesale.
echo ""
echo "--- Scenario CANON-MERGE-SUPPRESSED: DF_VERIFY_ROLE=merge emits NO selective canonical-config-path leaf ---"
plan_for_staged_role merge docs/canon_merge_probe.md
assert "CANON-MERGE-SUPPRESSED-vacuity: the merge-role plan was captured (the negative pin below is not vacuous)" \
    test -n "$PLAN_OUT"
assert "CANON-MERGE-SUPPRESSED: no selective tests/infra/test_orchestrator_config_canonical_path.sh leaf (run_all.sh owns it wholesale there)" \
    plan_lacks 'test_orchestrator_config_canonical_path'

# ---------------------------------------------------------------------------
# Scenario 2: gui/src frontend TS -> GUI only, no cargo
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario 2: gui/src/*.ts -> GUI only (Rust skipped) ---"
plan_for staged gui/src/editor/foo.ts
assert "gui/src: scope decision RUN_RUST=0 RUN_GUI=1 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=1 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "gui/src: GUI npm block present" plan_has 'cd gui &&'
assert "gui/src: no cargo clippy" plan_lacks 'cargo clippy'
assert "gui/src: no cargo test/nextest pass" plan_lacks 'cargo (test|nextest run) --workspace'
assert "gui/src: no gated OCCT pass" plan_lacks 'cargo-test-occt-gated\.sh'
assert "gui/src: no tree-sitter generate (Rust prereq)" plan_lacks 'tree-sitter-generate'

# ---------------------------------------------------------------------------
# Scenario 3: non-OCCT crate -> Rust+GUI, ungated tail only (no gated pass)
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario 3: crates/reify-doc (non-OCCT) -> ungated tail, NO gated ---"
plan_for staged crates/reify-doc/src/lib.rs
assert "reify-doc: scope decision RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "reify-doc: clippy present" plan_has 'cargo clippy --workspace'
# RUNNER-AGNOSTIC PLAN-SHAPE ASSERTS (task 5604). From here on, every
# plan_has/plan_lacks that names the test pass matches the ERE alternation
# `cargo (test|nextest run)` rather than the literal `cargo nextest run`, so
# these asserts check plan SHAPE rather than runner identity. Rationale and
# verify.sh's two emission branches: see the "WHY THE FALLBACK IS
# SHAPE-IDENTICAL" block in tests/infra/test_verify_nextest_absent_suites.sh,
# which is the canonical copy and is what pins this suite (S5, floor 153).
# Runner identity itself is pinned separately by the `nextest=N` plan header,
# which tests/infra/test_verify_nextest_probe.sh owns.
# The assert TITLES still say "nextest" — deliberately left alone, so they
# keep matching the FAIL lines recorded in that guard's audit trail.
assert "reify-doc: nextest workspace pass present (no --exclude, OCCT folded in, task 4451)" plan_has 'cargo (test|nextest run) --workspace'
assert "reify-doc: nextest workspace pass has NO --exclude (task 4451: OCCT in pool)" plan_lacks 'cargo (test|nextest run) --workspace.*--exclude'
assert "reify-doc: gated OCCT pass ABSENT" plan_lacks 'cargo-test-occt-gated\.sh'

# ---------------------------------------------------------------------------
# Scenario 4: OCCT-touching crate -> gated + ungated
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario 4: crates/reify-eval (OCCT-touching) -> gated + ungated ---"
plan_for staged crates/reify-eval/src/cache.rs
assert "reify-eval: scope decision RUN_OCCT_GATE=1" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_OUT"
assert "reify-eval: no gated OCCT pass (task 4451: OCCT folded into nextest pool)" plan_lacks 'cargo-test-occt-gated\.sh'
assert "reify-eval: nextest workspace pass present (OCCT folded in, task 4451)" plan_has 'cargo (test|nextest run) --workspace'
assert "reify-eval: nextest workspace pass has NO --exclude (task 4451)" plan_lacks 'cargo (test|nextest run) --workspace.*--exclude'

# ---------------------------------------------------------------------------
# Scenario 5: gui/src-tauri (Rust crate, OCCT-clean) -> Rust+GUI, no gate
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario 5: gui/src-tauri -> Rust+GUI, OCCT-clean (no gated pass) ---"
plan_for staged gui/src-tauri/src/main.rs
assert "gui/src-tauri: scope decision RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "gui/src-tauri: clippy present" plan_has 'cargo clippy --workspace'
assert "gui/src-tauri: gated OCCT pass ABSENT" plan_lacks 'cargo-test-occt-gated\.sh'

# ---------------------------------------------------------------------------
# Scenario 6: workspace-global (Cargo.lock) -> conservative gate
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario 6: Cargo.lock -> workspace-global, gated ---"
plan_for staged Cargo.lock
assert "Cargo.lock: scope decision RUN_OCCT_GATE=1" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_OUT"
assert "Cargo.lock: no gated OCCT pass (task 4451: OCCT folded into nextest pool)" plan_lacks 'cargo-test-occt-gated\.sh'
assert "Cargo.lock: nextest workspace pass present with no --exclude (task 4451)" plan_has 'cargo (test|nextest run) --workspace'
assert "Cargo.lock: nextest workspace pass has NO --exclude (OCCT folded in)" plan_lacks 'cargo (test|nextest run) --workspace.*--exclude'

# ---------------------------------------------------------------------------
# Scenario 7: unrecognised path -> conservative rust+gui+gate
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario 7: unknown top-level path -> conservative gate ---"
plan_for staged some_unrecognised_file
assert "unknown path: scope decision RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_OUT"

# ---------------------------------------------------------------------------
# Scenario 8: MERGE_HEAD forces --scope all even with a docs-only stage
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario 8: MERGE_HEAD present forces --scope all ---"
# Stage a docs-only change (would normally be RUN_RUST=0) but plant a MERGE_HEAD.
printf 'x\n' > "$FIX/docs/note.md" 2>/dev/null || { mkdir -p "$FIX/docs"; printf 'x\n' > "$FIX/docs/note.md"; }
git -C "$FIX" add docs/note.md
: > "$FIX/.git/MERGE_HEAD"
MERGE_OUT="$(cd "$FIX" && bash scripts/verify.sh all --profile debug --scope staged --include-infra --print-plan)"
rm -f "$FIX/.git/MERGE_HEAD"
git -C "$FIX" reset -q -- . 2>/dev/null || true
rm -f "$FIX/docs/note.md"
assert "MERGE_HEAD: docs-only stage is overridden to full scope (RUN_RUST=1 RUN_OCCT_GATE=1)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$MERGE_OUT"
assert "MERGE_HEAD: scope reported as all in plan header" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=all"' _ "$MERGE_OUT"

# ---------------------------------------------------------------------------
# Scenario 9: --print-plan is a pure dry run (exit 0, no index mutation)
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario 9: --print-plan leaves the index untouched ---"
_before="$(git -C "$FIX" status --porcelain)"
(cd "$FIX" && bash scripts/verify.sh test --scope all --print-plan >/dev/null)
_after="$(git -C "$FIX" status --porcelain)"
assert "print-plan does not mutate the working tree/index" \
    test "$_before" = "$_after"

# ===========================================================================
# Branch-scope scenarios (--scope branch): verify.sh derives changed files
# from `git diff --name-only "$merge_base"` instead of `git diff --cached`.
# ===========================================================================

FIX_B=""
make_branch_fixture FIX_B

# FIX_MOD — shared fixture for the MODIFY, DELETE and RENAME vectors of the
# B-KLOC-*, B-PDIAG-* and B-PDOCCOVER-* scenario families below. An `M`, `D` or
# `R` status requires each target file to already exist at the merge-base, so
# (like B-KLOC-mod-*'s dedicated fixture used to) it can't reuse
# plan_for_branch's shared FIX_B — seeding these targets into FIX_B's `main`
# would leak them into every OTHER branch scenario's diff (they all share
# FIX_B's base). Unlike a private per-scenario fixture, ALL targets are seeded
# into ONE fixture's merge-base commit, up front, a single time: a file
# committed at the merge-base but left untouched on a given scenario's
# task-branch simply never appears in that scenario's `git diff <merge-base>`,
# so sharing one fixture is behaviourally identical to giving each scenario its
# own — at a quarter of the setup cost (one mktemp + script-copy +
# assert_source_closure_copied + git init instead of four). Left dirty;
# reclaimed by the existing EXIT trap via _TMPDIRS (FIX_B5/FIX_C5/
# FIX_KLOC_MERGE dedicated-inline-fixture idiom).
FIX_MOD=""
make_branch_fixture FIX_MOD
for _f in crates/reify-eval/tests/harness_probe/nested.rs \
          crates/reify-eval/tests/harness_probe.rs \
          crates/reify-eval/tests/zz_grandfathered.rs \
          crates/reify-eval/tests/foo.rs \
          crates/reify-eval/src/lib.rs \
          crates/reify-mcp/src/tools/chunks/pdoccover_probe.md \
          crates/reify-compiler/src/pdoccover_probe.rs \
          crates/reify-audit/pdoccover-baseline.txt; do
    mkdir -p "$FIX_MOD/$(dirname "$_f")"
    printf 'seed\n' > "$FIX_MOD/$_f"
    git -C "$FIX_MOD" add "$_f"
done
git -C "$FIX_MOD" commit -q -m "seed MODIFY/DELETE/RENAME-vector targets"

# ---------------------------------------------------------------------------
# Scenario B1: docs-only branch -> nothing heavy (empty plan)
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B1: docs-only branch -> no Rust, no GUI, empty plan ---"
plan_for_branch docs/note.md
assert "branch/docs: scope decision RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "branch/docs: scope=branch reported in plan header" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=branch"' _ "$PLAN_OUT"
assert "branch/docs: zero command leaves (empty plan)" \
    test "$(plan_cmdcount)" -eq 0

# ---------------------------------------------------------------------------
# Scenario PG-1b: branch-scope twin of PG-1 (task 5536). Lives here, not
# beside its PG-* siblings above, because plan_for_branch's FIX_B is not
# built until this section — the block above runs before it.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PG-1b: docs + manifest + NEW prd-gate .ri fixture on a BRANCH -> no heavy checks ---"
plan_for_branch docs/prds/v0_6/foo.md docs/prds/v0_6/foo.capability-manifest.yaml \
    tests/prd-gate/fixtures/new_prd_fixture.ri
assert "PG-1b/branch docs+fixture: scope decision RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "PG-1b/branch docs+fixture: zero command leaves (empty plan)" \
    test "$(plan_cmdcount)" -eq 0

# ---------------------------------------------------------------------------
# Scenario PT-CTRL-BRANCH: per-task --scope branch lanes are untouched by the
# cheap PTODO gate (task 6817's selector is keyed on SCOPE=staged only — task
# 5125's merge-tier-only PTODO stands deliberately for branch scope). Lives
# here, not beside PT-1/PT-DRIFT above, because plan_for_branch's FIX_B is
# not built until this section (mirrors why PG-1b lives here too).
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PT-CTRL-BRANCH: staged->branch twin of PT-1 -> NO cheap PTODO gate leaf, still zero command leaves (control) ---"
plan_for_branch tests/prd-gate/fixtures/new_prd_fixture.ri
assert "PT-CTRL-BRANCH: plan lacks the cheap PTODO gate leaf (task 5125's merge-tier-only PTODO stands for --scope branch; the merge gate remains the authority there)" \
    plan_lacks 'tests/infra/test_reify_audit_ptodo\.sh'
assert "PT-CTRL-BRANCH: still zero command leaves (--scope branch is untouched by task 6817)" \
    test "$(plan_cmdcount)" -eq 0

# ---------------------------------------------------------------------------
# Scenario CT-CTRL-BRANCH: the staged->branch twin of CT-1. task #7831's
# selector is keyed on SCOPE=staged only, and that narrowness is the POINT,
# not an oversight: what #7831 closes is a PATH ASYMMETRY, and a --scope
# branch lane has no asymmetry to close — a task branch reaches `main` through
# the merge tier, where run_all.sh runs this gate wholesale, so a stale
# citation introduced on a branch already fails at that branch's OWN merge.
# Only the hook-gated `git commit` on `main` had no later gate. Lives here,
# not beside CT-1 above, because plan_for_branch's FIX_B is not built until
# this section (mirrors PG-1b and PT-CTRL-BRANCH).
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario CT-CTRL-BRANCH: staged->branch twin of CT-1 -> NO cited-test-path gate leaf (control) ---"
plan_for_branch docs/ct_branch_probe.md
assert "CT-CTRL-BRANCH: plan lacks the cited-test-path gate leaf (--scope branch keeps the merge tier as the authority)" \
    plan_lacks 'tests/infra/test_cited_test_paths_resolve\.sh'
assert "CT-CTRL-BRANCH: still zero command leaves (--scope branch is untouched by task #7831)" \
    test "$(plan_cmdcount)" -eq 0

# ---------------------------------------------------------------------------
# Scenario CANON-CTRL-BRANCH: the staged->branch twin of CANON-1. A task branch
# reaches `main` through the merge tier, where run_all.sh runs this file
# wholesale, so --scope branch has no path asymmetry to close (CT-CTRL-BRANCH
# above argues it in full). Lives here because plan_for_branch is not defined
# until this section.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario CANON-CTRL-BRANCH: staged->branch twin of CANON-1 -> NO canonical-config-path gate leaf (control) ---"
plan_for_branch docs/canon_branch_probe.md
assert "CANON-CTRL-BRANCH: plan lacks the canonical-config-path gate leaf (--scope branch keeps the merge tier as the authority)" \
    plan_lacks 'tests/infra/test_orchestrator_config_canonical_path\.sh'
assert "CANON-CTRL-BRANCH: still zero command leaves (--scope branch is untouched by task #7797)" \
    test "$(plan_cmdcount)" -eq 0

# ---------------------------------------------------------------------------
# Scenario PT-RATCHET-BRANCH: the ratchet-required knob is armed for the
# main-landing gate ONLY, never for a per-task --scope branch lane (task 7006).
# Lives here rather than beside PT-RATCHET-REQ above for the same reason
# PT-CTRL-BRANCH does: plan_for_branch's FIX_B is not built until this section.
#
# A swept .py with an infra-map row, so a selective-infra leaf IS emitted under
# --scope branch and the pin cannot pass merely because the plan is empty.
# Rationale for the asymmetry: on a task branch, guard rc 125 with a PRESENT
# binary is still reachable, because a FAILED rebuild leaves the older binary
# executable (since #7691 a successful no-op rebuild of cargo's own artifact
# returns 0, so a stamped warm-lane target/ alone no longer lands there).
# Arming the knob on branch scope would turn that failed rebuild into a hard
# RED on the lane; the hook-gated --scope staged path is different in kind,
# being the last gate before a commit lands on main.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PT-RATCHET-BRANCH: staged->branch twin of PT-RATCHET-REQ -> no ratchet-required knob anywhere in the plan (control) ---"
plan_for_branch scripts/prd-capability-check.py
_PT_BR_LEAF="$(printf '%s\n' "$PLAN_OUT" | grep 'test_prd_capability_check' | head -1)" || true
assert "PT-RATCHET-BRANCH-vacuity: a selective-infra leaf WAS emitted under --scope branch (the negative pin below is not vacuous)" \
    test -n "$_PT_BR_LEAF"
assert "PT-RATCHET-BRANCH: NO plan line carries REIFY_PTODO_RATCHET_REQUIRED (a FAILED rebuild still reaches rc-125-with-present-binary on a task branch, and a hard refusal would red that lane)" \
    plan_lacks 'REIFY_PTODO_RATCHET_REQUIRED'

# ---------------------------------------------------------------------------
# Scenario PT-RATCHET-FUTUREROW: the branch-scope guard inside
# selected_infra_leaf_env, exercised on the one input that actually reaches it.
#
# PT-RATCHET-BRANCH above is a whole-plan negative, and it passes for the
# uninteresting reason: under --scope branch nothing produces the ptodo glob
# token at all, so the helper's matching case arm is never entered. The arm
# exists SOLELY for the case its own comment describes — a future
# verify-pipeline-infra-tests.txt row mapping some artifact to that exact path,
# which would feed the token to the helper under branch scope — and until that
# row exists, no capture in this file distinguishes "the arm declines to arm
# the knob" from "the arm aborts verify.sh outright". Those are not the same
# outcome: the helper's output is consumed by a plain assignment under
# `set -euo pipefail`, so an arm whose last command is a FALSE test returns 1,
# takes the enclosing function and the whole script down with it, and emits no
# plan at all.
#
# So simulate the row. The fixture's map is a copy, and it is committed on the
# fixture's main BEFORE the capture (rather than left dirty in the working
# tree) because --scope branch diffs merge-base(main, HEAD) against the WORKING
# TREE: a dirty map would enter the changed-file set and select its own guard
# glob, muddying the capture. The artifact is the same crates/reify-doc path
# Scenario B2 uses, so the scope classification is one already pinned here.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PT-RATCHET-FUTUREROW: a mapped infra-map row for the ptodo path under --scope branch -> un-armed leaf, not an aborted plan ---"
_PT_FR_MAP="scripts/verify-pipeline-infra-tests.txt"
printf 'crates/reify-doc/src/lib.rs\ttests/infra/test_reify_audit_ptodo.sh\n' >> "$FIX_B/$_PT_FR_MAP"
git -C "$FIX_B" add "$_PT_FR_MAP"
git -C "$FIX_B" commit -q -m "simulated future infra-map row"
plan_for_branch crates/reify-doc/src/lib.rs
git -C "$FIX_B" reset --hard -q HEAD~1
_PT_FR_LEAF="$(printf '%s\n' "$PLAN_OUT" | grep 'test_reify_audit_ptodo\.sh' | head -1)" || true
assert "PT-RATCHET-FUTUREROW-vacuity: the mapped row DID emit a ptodo leaf under --scope branch (so the helper's case arm was really entered, and the plan is not empty)" \
    test -n "$_PT_FR_LEAF"
assert "PT-RATCHET-FUTUREROW: that leaf is UN-ARMED (the branch-scope guard declines gracefully; it must not abort the plan)" \
    bash -c '! printf "%s\n" "$1" | grep -qF "REIFY_PTODO_RATCHET_REQUIRED"' _ "$_PT_FR_LEAF"

# ---------------------------------------------------------------------------
# Scenario B2: non-OCCT crate branch -> ungated Rust tail, no gated pass
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B2: crates/reify-doc (non-OCCT) branch -> ungated tail, NO gated ---"
plan_for_branch crates/reify-doc/src/lib.rs
assert "branch/reify-doc: scope decision RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "branch/reify-doc: clippy present" plan_has 'cargo clippy --workspace'
assert "branch/reify-doc: nextest workspace pass present (no --exclude, task 4451)" plan_has 'cargo (test|nextest run) --workspace'
assert "branch/reify-doc: nextest workspace pass has NO --exclude (OCCT folded in, task 4451)" plan_lacks 'cargo (test|nextest run) --workspace.*--exclude'
assert "branch/reify-doc: gated OCCT pass ABSENT" plan_lacks 'cargo-test-occt-gated\.sh'

# ---------------------------------------------------------------------------
# Scenario B3: gui/src frontend-only branch -> GUI only, no cargo
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B3: gui/src/*.ts branch -> GUI only (Rust skipped) ---"
plan_for_branch gui/src/editor/foo.ts
assert "branch/gui/src: scope decision RUN_RUST=0 RUN_GUI=1 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=1 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "branch/gui/src: GUI npm block present" plan_has 'cd gui &&'
assert "branch/gui/src: no cargo clippy" plan_lacks 'cargo clippy'
assert "branch/gui/src: no cargo test/nextest pass" plan_lacks 'cargo (test|nextest run) --workspace'
assert "branch/gui/src: no gated OCCT pass" plan_lacks 'cargo-test-occt-gated\.sh'
assert "branch/gui/src: no tree-sitter generate" plan_lacks 'tree-sitter-generate'

# ---------------------------------------------------------------------------
# Scenario B5: staged-but-uncommitted working-tree change -> still classified
# ---------------------------------------------------------------------------
# plan_for_branch always commits changes, so the branch scenarios above only
# exercise the committed path of `git diff $MERGE_BASE`. This scenario
# exercises the uncommitted (staged) path: a file `git add`-ed but not yet
# committed is still visible to `git diff $MERGE_BASE` because that command
# compares the merge-base commit to the WORKING TREE (not to HEAD), and a
# staged file exists on disk with its new content.
echo ""
echo "--- Scenario B5: staged-but-not-committed change -> --scope branch still classifies it ---"
FIX_B5=""
make_branch_fixture FIX_B5
git -C "$FIX_B5" checkout -q -b task-branch
mkdir -p "$FIX_B5/crates/reify-doc/src"
printf 'x\n' > "$FIX_B5/crates/reify-doc/src/lib.rs"
git -C "$FIX_B5" add crates/reify-doc/src/lib.rs
# Intentionally NOT committed — the staged file is on disk, so
# `git diff "$_MERGE_BASE"` sees it via the working-tree comparison.
PLAN_B5="$(cd "$FIX_B5" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
# FIX_B5 left dirty; cleaned up by the EXIT trap via _TMPDIRS.
assert "B5/staged-uncommitted: RUN_RUST=1 (staged file classified by --scope branch)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1"' _ "$PLAN_B5"
assert "B5/staged-uncommitted: gated OCCT pass ABSENT (reify-doc is non-OCCT)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo-test-occt-gated"' _ "$PLAN_B5"

# ---------------------------------------------------------------------------
# Scenario B6: OCCT-touching crate branch -> gated pass present
# ---------------------------------------------------------------------------
# The staged-scope suite covers the OCCT->gate path (Scenarios 4/5/6/9).
# This scenario verifies that --scope branch also correctly sets RUN_OCCT_GATE=1
# and includes cargo-test-occt-gated.sh when a declared OCCT crate is changed —
# i.e. the fail-wide paths (B4/C5) are not the only way to reach RUN_OCCT_GATE=1
# under branch scope.
echo ""
echo "--- Scenario B6: crates/reify-eval (OCCT-touching) branch -> gated pass present ---"
plan_for_branch crates/reify-eval/src/lib.rs
assert "branch/reify-eval: scope decision RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_OUT"
assert "branch/reify-eval: no gated OCCT pass (task 4451: OCCT folded into nextest pool)" plan_lacks 'cargo-test-occt-gated\.sh'
assert "branch/reify-eval: nextest workspace pass present (OCCT in pool, task 4451)" plan_has 'cargo (test|nextest run) --workspace'
assert "branch/reify-eval: nextest workspace pass has NO --exclude (task 4451)" plan_lacks 'cargo (test|nextest run) --workspace.*--exclude'
assert "branch/reify-eval: clippy present" plan_has 'cargo clippy --workspace'

# ---------------------------------------------------------------------------
# Scenario B4: MERGE_HEAD present + --scope branch -> forces scope=all
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B4: MERGE_HEAD + --scope branch -> forced scope=all ---"
# Use a branch fixture, commit a task change, plant MERGE_HEAD, run branch scope.
FIX_B4=""
make_branch_fixture FIX_B4
git -C "$FIX_B4" checkout -q -b task-branch
mkdir -p "$FIX_B4/crates/reify-doc/src"
printf 'x\n' > "$FIX_B4/crates/reify-doc/src/lib.rs"
git -C "$FIX_B4" add crates
git -C "$FIX_B4" commit -q -m "task changes"
: > "$FIX_B4/.git/MERGE_HEAD"
PLAN_B4="$(cd "$FIX_B4" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
rm -f "$FIX_B4/.git/MERGE_HEAD"
git -C "$FIX_B4" checkout -q main
git -C "$FIX_B4" branch -q -D task-branch
assert "B4/MERGE_HEAD+branch: scope=all in plan header (merge forces full scope)" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=all"' _ "$PLAN_B4"
assert "B4/MERGE_HEAD+branch: full scope (RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_B4"

# ---------------------------------------------------------------------------
# Scenario C5: no local main ref -> fail-wide to scope=all (contract C5)
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario C5: no local main ref -> fail-wide to scope=all ---"
FIX_C5=""
make_branch_fixture FIX_C5
git -C "$FIX_C5" branch -m main work  # rename main so no local 'main' ref exists
PLAN_C5="$(cd "$FIX_C5" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
assert "C5/no-main: scope=all in plan header (fail-wide, contract C5)" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=all"' _ "$PLAN_C5"
assert "C5/no-main: full scope forced (RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_C5"

# ---------------------------------------------------------------------------
# Scenario B-KLOC: new top-level standalone crate test file on a branch
# triggers the harness-kLOC guard (task 5328). Task 5621 broadens the trigger
# to ALSO accept a nested harness-module file
# (crates/<c>/tests/harness_<subsystem>/**, recursive) as an accepted trigger
# shape alongside the top-level-standalone and harness-root vectors — NOT
# because today's landed rule (a) sums nested-file lines into its measure (it
# doesn't: harness_layout_violations() globs only the top-level *.rs and
# `wc -l`s just the harness_*.rs root itself), but because it is the
# forward-compatible trigger for task #5463 (in-progress, un-landed — tracked
# to change rule (a) to sum the root plus its whole harness_<subsystem>/
# subtree), and — even before #5463 lands — a cheap, redundant
# belt-and-braces net for a nested edit whose C1-required root `#[path] mod`
# companion edit is missing from the same branch diff.
#
# tests/infra/test_harness_kloc_cap.sh (the C2 anti-re-accretion guard) has no
# row in scripts/verify-pipeline-infra-tests.txt (its trigger is not a single
# artifact path — it is *adding* a new top-level standalone
# crates/<c>/tests/*.rs file, OR a nested crates/<c>/tests/harness_*/** file,
# in one of the 5 consolidatable crates). This exercises
# select_harness_kloc_guard()'s own changed-file scan (git diff --name-status
# --diff-filter=AM against the merge-base; per-shape status policy documented
# in the B-KLOC-mod-* block below), wired into SELECTED_INFRA_GLOBS alongside
# select_infra_tests(). Positive cases pin two of the 5 consolidatable crates
# via the top-level vector, plus a further two via the nested-harness-module
# vector (one exercising recursion below the module dir). Boundary cases
# guard against over-firing on a source file, a nested file OUTSIDE any
# harness_*/ module dir, and a non-consolidatable crate's test (both the
# top-level and the nested-harness-module shape).
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B-KLOC: new crates/reify-eval/tests/*.rs branch -> harness-kLOC guard selected ---"
plan_for_branch crates/reify-eval/tests/zz_prd_probe.rs
assert "B-KLOC/reify-eval: plan contains test_harness_kloc_cap.sh (guard wired as selective pole)" \
    plan_has 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-2: new crates/reify-compiler/tests/*.rs branch -> harness-kLOC guard selected (pins >1 of the 5 crates) ---"
plan_for_branch crates/reify-compiler/tests/zz_probe.rs
assert "B-KLOC-2/reify-compiler: plan contains test_harness_kloc_cap.sh" \
    plan_has 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-src: crates/reify-eval/src/lib.rs branch (source file, not a test) -> guard NOT selected (no-op boundary) ---"
plan_for_branch crates/reify-eval/src/lib.rs
assert "B-KLOC-src: plan LACKS test_harness_kloc_cap.sh (src file, not a top-level test)" \
    plan_lacks 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-nested: crates/reify-eval/tests/harness_probe/nested.rs branch (nested harness-module file) -> guard selected (forward-looking/belt-and-braces trigger) ---"
plan_for_branch crates/reify-eval/tests/harness_probe/nested.rs
assert "B-KLOC-nested: plan contains test_harness_kloc_cap.sh (nested harness-module file is an accepted trigger shape, ahead of #5463's rule-(a) aggregate)" \
    plan_has 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-nested-deep: crates/reify-cli/tests/harness_cli/sub/deep.rs branch (recursion below the module dir) -> guard selected (2nd crate) ---"
plan_for_branch crates/reify-cli/tests/harness_cli/sub/deep.rs
assert "B-KLOC-nested-deep: plan contains test_harness_kloc_cap.sh (recursive nested harness-module file)" \
    plan_has 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-nested-nonharness: crates/reify-eval/tests/common/helper.rs branch (nested, NOT under a harness_*/ module dir) -> guard NOT selected (no-op boundary) ---"
plan_for_branch crates/reify-eval/tests/common/helper.rs
assert "B-KLOC-nested-nonharness: plan LACKS test_harness_kloc_cap.sh (nested file outside any harness_*/ module dir is not an accepted trigger shape, today or under #5463's future aggregate)" \
    plan_lacks 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-nested-noncons: crates/reify-doc/tests/harness_probe/nested.rs branch (nested harness-module shape, crate NOT one of the 5 consolidatable) -> guard NOT selected (no-op boundary) ---"
plan_for_branch crates/reify-doc/tests/harness_probe/nested.rs
assert "B-KLOC-nested-noncons: plan LACKS test_harness_kloc_cap.sh (reify-doc is not consolidatable, even for the nested-harness-module vector)" \
    plan_lacks 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-noncons: crates/reify-doc/tests/probe.rs branch (crate NOT one of the 5 consolidatable) -> guard NOT selected (no-op boundary) ---"
plan_for_branch crates/reify-doc/tests/probe.rs
assert "B-KLOC-noncons: plan LACKS test_harness_kloc_cap.sh (reify-doc is not consolidatable)" \
    plan_lacks 'tests/infra/test_harness_kloc_cap\.sh'

# ---------------------------------------------------------------------------
# Scenario B-KLOC-mod-*: MODIFY (not ADD) vector, task 5621. --diff-filter is
# broadened to A+M for the harness root and nested harness-module files ONLY:
# a modified harness root grows that harness's rule-(a) kLOC measure exactly
# like an added one, and is also the only diff trace a rename-based
# consolidation absorb leaves (--diff-filter excludes R entries — pinned
# below by Scenario B-KLOC-rename). A modified NESTED harness-module file is
# accepted for the same forward-looking/belt-and-braces reasons the ADD
# vector is (see the B-KLOC family header above and the block header comment
# in scripts/verify.sh) — not because it moves today's rule-(a) measure,
# which today reads only the root. A modified top-level non-harness
# standalone stays ADDS-ONLY — rule-(b) re-accretion is an ADD by
# construction, so widening that shape to M would fire on ordinary edits to
# an already-grandfathered file for zero possible signal.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B-KLOC-mod-nested: crates/reify-eval/tests/harness_probe/nested.rs branch MODIFY -> guard selected ---"
plan_for_branch_modify crates/reify-eval/tests/harness_probe/nested.rs
assert "B-KLOC-mod-nested: plan contains test_harness_kloc_cap.sh (modified nested harness-module file is an accepted trigger shape, ahead of #5463's rule-(a) aggregate)" \
    plan_has 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-mod-root: crates/reify-eval/tests/harness_probe.rs branch MODIFY -> guard selected ---"
plan_for_branch_modify crates/reify-eval/tests/harness_probe.rs
assert "B-KLOC-mod-root: plan contains test_harness_kloc_cap.sh (modified harness root grows the measure; also the only visible trace of a rename-based absorb)" \
    plan_has 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-rename: crates/reify-eval/tests/foo.rs branch RENAME into harness_probe/ + root #[path] mod edit -> guard selected (pins the rename-absorb vector the A+M broadening exists for) ---"
plan_for_branch_rename crates/reify-eval/tests/foo.rs crates/reify-eval/tests/harness_probe/foo.rs \
    crates/reify-eval/tests/harness_probe.rs '#[path = "harness_probe/foo.rs"] mod foo;'
assert "B-KLOC-rename: plan contains test_harness_kloc_cap.sh (rename-based consolidation absorb: git's default rename detection excludes the R100 mv, so the root's M carries the trigger)" \
    plan_has 'tests/infra/test_harness_kloc_cap\.sh'

echo ""
echo "--- Scenario B-KLOC-mod-standalone: crates/reify-eval/tests/zz_grandfathered.rs branch MODIFY -> guard NOT selected (adds-only boundary) ---"
plan_for_branch_modify crates/reify-eval/tests/zz_grandfathered.rs
assert "B-KLOC-mod-standalone: plan LACKS test_harness_kloc_cap.sh (top-level non-harness standalone stays adds-only; modifying an already-grandfathered file is a no-op)" \
    plan_lacks 'tests/infra/test_harness_kloc_cap\.sh'
assert "B-KLOC-mod-standalone: plan non-empty (helper produced a real plan — an empty capture can't masquerade as this negative result)" \
    plan_has 'cargo clippy --workspace'

echo ""
echo "--- Scenario B-KLOC-mod-src: crates/reify-eval/src/lib.rs branch MODIFY -> guard NOT selected (helper sanity) ---"
plan_for_branch_modify crates/reify-eval/src/lib.rs
assert "B-KLOC-mod-src: plan LACKS test_harness_kloc_cap.sh (modified non-test file never fires)" \
    plan_lacks 'tests/infra/test_harness_kloc_cap\.sh'
assert "B-KLOC-mod-src: plan non-empty (helper produced a real plan — a modified crates/reify-eval/src/lib.rs forces the Rust poles)" \
    plan_has 'RUN_RUST=1'

# ---------------------------------------------------------------------------
# Scenario B-KLOC-merge: DF_VERIFY_ROLE=merge + a consolidatable-crate test add
# -> the selective harness-kLOC pole is NOT emitted (anti-double-fire, task
# 5328 amendment; reviewer_comprehensive test-coverage finding).
#
# select_harness_kloc_guard() only appends into SELECTED_INFRA_GLOBS under
# SCOPE="branch" (verify.sh:991), and DF_VERIFY_ROLE=merge|background forces
# SCOPE=all BEFORE that check runs (verify.sh:643-646) — so scope=branch is
# structurally impossible under the merge role and the selector never even
# scans the diff. The selective-infra emission block ALSO independently
# suppresses on DF_VERIFY_ROLE=merge|background (verify.sh:1864) — a second,
# redundant belt-and-braces guard. Either guard alone is sufficient for the
# exactly-once (INV-5) claim; this scenario locks the OBSERVABLE outcome (the
# pole is absent from the merge-role plan) so a regression to EITHER guard is
# caught here without needing to distinguish which one is doing the work.
# run_all.sh (not exercised by --print-plan) remains the sole runner of the
# guard at the merge tier, wholesale.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B-KLOC-merge: DF_VERIFY_ROLE=merge + crate-test add -> selective harness-kLOC pole NOT emitted (anti-double-fire, INV-5) ---"
FIX_KLOC_MERGE=""
make_branch_fixture FIX_KLOC_MERGE
git -C "$FIX_KLOC_MERGE" checkout -q -b task-branch
mkdir -p "$FIX_KLOC_MERGE/crates/reify-eval/tests"
printf 'x\n' > "$FIX_KLOC_MERGE/crates/reify-eval/tests/zz_prd_probe.rs"
git -C "$FIX_KLOC_MERGE" add crates/reify-eval/tests/zz_prd_probe.rs
git -C "$FIX_KLOC_MERGE" commit -q -m "task changes"
PLAN_KLOC_MERGE="$(cd "$FIX_KLOC_MERGE" && DF_VERIFY_ROLE=merge bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_KLOC_MERGE" checkout -q main
git -C "$FIX_KLOC_MERGE" branch -q -D task-branch
# FIX_KLOC_MERGE left dirty; cleaned up by the EXIT trap via _TMPDIRS.
assert "B-KLOC-merge: scope=all in plan header (DF_VERIFY_ROLE=merge forces full scope)" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=all"' _ "$PLAN_KLOC_MERGE"
assert "B-KLOC-merge: selective harness-kLOC pole ABSENT (run_all.sh owns it wholesale at the merge tier)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "tests/infra/test_harness_kloc_cap\.sh"' _ "$PLAN_KLOC_MERGE"

# ---------------------------------------------------------------------------
# Scenario B-KLOC-driftguard: select_harness_kloc_guard()'s hardcoded 5-crate
# whitelist (scripts/verify.sh) must equal the canonical consolidatable-crate
# list — the SINGLE SOURCE OF TRUTH in tests/infra/harness-layout-lib.sh
# (harness_layout_consolidatable_crates). Task 5328 introduced this guard;
# task 5300 made harness-layout-lib.sh the sole definition (both
# test_harness_kloc_cap.sh and check-harness-baseline-registration.sh source it
# rather than carrying their own literal array), so this guard now checks
# verify.sh's literal against the lib — not against another test's literal
# (which no longer exists as a sed-greppable line).
#
# verify.sh's whitelist is duplicated on purpose (sync comment beside
# select_harness_kloc_guard; design_decisions note that drift is non-catastrophic
# because the merge gate remains the wholesale authority), but silent drift would
# silently narrow early branch-scope coverage. This pins the "keep in sync" prose
# as an executable check: extract verify.sh's list as literal text (hermetic, no
# cargo) and the canonical list from the lib (sourced in a command-substitution
# subshell — pure bash, no cargo, no env pollution), and assert they name the same
# crates. Order-independent (sorted compare): both call sites use the list only
# for MEMBERSHIP tests, never order.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B-KLOC-driftguard: verify.sh crate whitelist == harness-layout-lib.sh canonical list ---"
_GUARD_CRATES_RAW="$(sed -n 's/^[[:space:]]*case " \(reify-[^"]*\) " in$/\1/p' "$REPO_ROOT/scripts/verify.sh")"
# xargs normalizes the lib's one-per-line output to single-spaced, no trailing
# space — matching _GUARD_CRATES_RAW's shape so the sorted compare below is exact.
_BASELINE_CRATES_RAW="$(source "$REPO_ROOT/tests/infra/harness-layout-lib.sh" && harness_layout_consolidatable_crates | xargs)"
assert "B-KLOC-driftguard: verify.sh's select_harness_kloc_guard whitelist line found exactly once" \
    test "$(printf '%s\n' "$_GUARD_CRATES_RAW" | grep -c .)" -eq 1
assert "B-KLOC-driftguard: harness-layout-lib.sh canonical crate list is non-empty" \
    test -n "$_BASELINE_CRATES_RAW"
_GUARD_CRATES_SORTED="$(printf '%s' "$_GUARD_CRATES_RAW" | tr ' ' '\n' | sort | tr '\n' ' ')"
_BASELINE_CRATES_SORTED="$(printf '%s' "$_BASELINE_CRATES_RAW" | tr ' ' '\n' | sort | tr '\n' ' ')"
assert "B-KLOC-driftguard: crate sets are identical (sorted) — verify.sh whitelist == harness-layout-lib.sh single source" \
    test "$_GUARD_CRATES_SORTED" = "$_BASELINE_CRATES_SORTED"

# ===========================================================================
# B-PDIAG-* scenarios (task #7691): the branch-scope PDIAG ratchet selector,
# select_pdiag_ratchet in scripts/verify.sh. Lives here, beside the B-KLOC-*
# family it mirrors, because it needs plan_for_branch and FIX_MOD.
# ===========================================================================
echo ""
echo "=== Branch-scope PDIAG ratchet selector (task #7691 B-PDIAG-* scenarios) ==="
_PDIAG_LEAF='tests/infra/test_reify_audit_pdiag\.sh'

# ---------------------------------------------------------------------------
# Scenario PDIAG-DRIFT: verify.sh's pdiag_swept_path is a DERIVED COPY of
# crates/reify-audit/src/pdiag.rs::is_swept_path. Rather than trusting a
# "keep in sync" comment, replay the Rust predicate's OWN unit-test corpus —
# every path its tests assert on, with the polarity they assert — through the
# selector: a path the Rust calls swept must emit the PDIAG leaf, and a path
# it refuses must not. Bidirectional, unlike PT-DRIFT: a bash copy that is
# too wide AND one that is too narrow both go RED. The corpus is re-derived
# from source on every run (same derive-from-source idiom as PT-DRIFT), so a
# new Rust test case joins it with no edit here.
#
# The corpus is only as complete as the Rust tests, so SCOPE_EXCLUDE_PREFIXES
# is re-derived separately: every prefix, even one added without a test case,
# must suppress the leaf for a `<prefix>src/...` path that the structural
# rules alone would sweep.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PDIAG-DRIFT: is_swept_path's own unit-test corpus, both polarities, through the branch-scope selector ---"
_PDIAG_RS="$REPO_ROOT/crates/reify-audit/src/pdiag.rs"
# Emits "<1|0> <path>": 1 for a path the Rust asserts IS swept, 0 for one it
# asserts is NOT. A `for path in [ ... ]` array is buffered and flushed with
# the polarity of the assert that follows it; a single-literal assert is
# emitted directly. The buffer resets at every `fn`, so an array feeding some
# other assertion never leaks in.
_PDIAG_CORPUS="$(awk '
    /^[[:space:]]*fn [a-z0-9_]+\(\)/      { n = 0 }
    /for path in \[/                      { inarr = 1; next }
    inarr && /^[[:space:]]*\] \{/         { inarr = 0; next }
    inarr { if (match($0, /"[^"]*"/)) buf[n++] = substr($0, RSTART + 1, RLENGTH - 2); next }
    /assert!\(is_swept_path\(path\)/      { for (i = 0; i < n; i++) print "1 " buf[i]; n = 0; next }
    /assert!\(!is_swept_path\(path\)/     { for (i = 0; i < n; i++) print "0 " buf[i]; n = 0; next }
    /assert!\(!?is_swept_path\("/ {
        pol = ($0 ~ /assert!\(!is_swept_path/) ? 0 : 1
        if (match($0, /"[^"]*"/)) print pol " " substr($0, RSTART + 1, RLENGTH - 2)
    }
' "$_PDIAG_RS")"
assert "PDIAG-DRIFT: derived corpus has at least one SWEPT path (the positive half is not vacuous)" \
    bash -c 'printf "%s\n" "$1" | grep -q "^1 "' _ "$_PDIAG_CORPUS"
assert "PDIAG-DRIFT: derived corpus has at least one NOT-swept path (the negative half is not vacuous)" \
    bash -c 'printf "%s\n" "$1" | grep -q "^0 "' _ "$_PDIAG_CORPUS"
# Completeness of the scrape itself: every is_swept_path( call in pdiag.rs's
# test module must be an assert form the awk above reads. A test reshaped into
# a form it does not recognise (a multi-line assert!, a (path, want) table)
# would otherwise drop out of the corpus while both floors above stay green.
_PDIAG_TEST_CALLS="$(awk '/^mod tests \{/ { t = 1 } t && /is_swept_path\(/ && !/^[[:space:]]*\/\// { c++ } END { print c + 0 }' "$_PDIAG_RS")"
_PDIAG_READ_CALLS="$(awk '/^mod tests \{/ { t = 1 } t && /assert!\(!?is_swept_path\(/ { c++ } END { print c + 0 }' "$_PDIAG_RS")"
assert "PDIAG-DRIFT: every is_swept_path call in pdiag.rs's tests is a form the scraper reads ($_PDIAG_READ_CALLS of $_PDIAG_TEST_CALLS)" \
    [ "$_PDIAG_TEST_CALLS" -eq "$_PDIAG_READ_CALLS" ]
while read -r _pd_pol _pd_path; do
    [ -n "$_pd_path" ] || continue
    plan_for_branch "$_pd_path"
    if [ "$_pd_pol" = "1" ]; then
        assert "PDIAG-DRIFT: $_pd_path (is_swept_path: true) -> PDIAG leaf emitted" \
            plan_has "$_PDIAG_LEAF"
    else
        assert "PDIAG-DRIFT: $_pd_path (is_swept_path: false) -> NO PDIAG leaf" \
            plan_lacks "$_PDIAG_LEAF"
    fi
done <<< "$_PDIAG_CORPUS"

_PDIAG_PREFIXES="$(sed -n '/^const SCOPE_EXCLUDE_PREFIXES/,/^\];/p' "$_PDIAG_RS" \
    | sed -n 's/^[[:space:]]*"\([^"]*\)",.*/\1/p')"
assert "PDIAG-DRIFT: derived SCOPE_EXCLUDE_PREFIXES set is NON-EMPTY (guard is not vacuous)" \
    test -n "$_PDIAG_PREFIXES"
while IFS= read -r _pd_prefix; do
    [ -n "$_pd_prefix" ] || continue
    plan_for_branch "${_pd_prefix}src/pdiag_drift_probe.rs"
    assert "PDIAG-DRIFT: ${_pd_prefix}src/pdiag_drift_probe.rs (SCOPE_EXCLUDE_PREFIXES) -> NO PDIAG leaf" \
        plan_lacks "$_PDIAG_LEAF"
done <<< "$_PDIAG_PREFIXES"

# ---------------------------------------------------------------------------
# Scenario B-PDIAG-*: the diff-status and non-.rs boundaries the corpus above
# does not reach. Every plan_for_branch capture there is an ADD, so the MODIFY,
# RENAME and DELETE vectors are pinned here on FIX_MOD, whose merge-base
# already carries crates/reify-eval/src/lib.rs.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B-PDIAG-mod: MODIFY of a swept file (crates/reify-eval/src/lib.rs) -> PDIAG leaf emitted ---"
plan_for_branch_modify crates/reify-eval/src/lib.rs
assert "B-PDIAG-mod: plan contains test_reify_audit_pdiag.sh (M can raise a row: Exceeded is High)" \
    plan_has "$_PDIAG_LEAF"

echo ""
echo "--- Scenario B-PDIAG-rename: pure RENAME of a swept file -> PDIAG leaf emitted (the moved sites have no baseline row) ---"
# The root argument is a NON-swept file, so the only swept trace in the diff is
# the rename itself; without --no-renames it would be an R entry that
# --diff-filter=AM drops, and this would go RED.
plan_for_branch_rename crates/reify-eval/src/lib.rs crates/reify-eval/src/moved.rs \
    crates/reify-eval/tests/foo.rs '// touched'
assert "B-PDIAG-rename: plan contains test_reify_audit_pdiag.sh (a moved file is a High NewFile until the baseline is regenerated)" \
    plan_has "$_PDIAG_LEAF"

echo ""
echo "--- Scenario B-PDIAG-del: DELETE-only of a swept file -> NO PDIAG leaf (an OrphanRow is Medium, never RED) ---"
git -C "$FIX_MOD" checkout -q -b task-branch
git -C "$FIX_MOD" rm -q crates/reify-eval/src/lib.rs
git -C "$FIX_MOD" commit -q -m "delete a swept file"
PLAN_OUT="$(cd "$FIX_MOD" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_MOD" checkout -q main
git -C "$FIX_MOD" branch -q -D task-branch
assert "B-PDIAG-del-vacuity: the deletion reached decide_scope (RUN_RUST=1), so the absence below is the selector's choice" \
    plan_has 'RUN_RUST=1'
assert "B-PDIAG-del: plan LACKS test_reify_audit_pdiag.sh" \
    plan_lacks "$_PDIAG_LEAF"

echo ""
echo "--- Scenario B-PDIAG-baseline: the baseline manifest alone -> PDIAG leaf emitted (the ratchet's other operand) ---"
plan_for_branch crates/reify-audit/pdiag-baseline.txt
assert "B-PDIAG-baseline: plan contains test_reify_audit_pdiag.sh" \
    plan_has "$_PDIAG_LEAF"

echo ""
echo "--- Scenario B-PDIAG-neg: tests/ path, non-.rs under src/, docs-only -> NO PDIAG leaf ---"
plan_for_branch crates/reify-eval/tests/pdiag_probe.rs
assert "B-PDIAG-neg/tests: crates/reify-eval/tests/*.rs -> plan LACKS test_reify_audit_pdiag.sh" \
    plan_lacks "$_PDIAG_LEAF"
plan_for_branch crates/reify-eval/src/pdiag_probe.txt
assert "B-PDIAG-neg/non-rs: crates/reify-eval/src/*.txt -> plan LACKS test_reify_audit_pdiag.sh" \
    plan_lacks "$_PDIAG_LEAF"
plan_for_branch docs/note.md
assert "B-PDIAG-neg/docs: docs-only branch -> plan LACKS test_reify_audit_pdiag.sh" \
    plan_lacks "$_PDIAG_LEAF"
assert "B-PDIAG-neg/docs: docs-only branch stays a zero-command plan" \
    test "$(plan_cmdcount)" -eq 0

echo ""
echo "--- Scenario B-PDIAG-staged: a staged swept .rs -> NO PDIAG leaf (the selector is branch-scope only) ---"
plan_for staged crates/reify-eval/src/pdiag_probe.rs
assert "B-PDIAG-staged: plan LACKS test_reify_audit_pdiag.sh" \
    plan_lacks "$_PDIAG_LEAF"

# ---------------------------------------------------------------------------
# Scenario B-PDIAG-merge / B-PDIAG-all: no SELECTIVE PDIAG leaf under the
# merge role or --scope all — run_all.sh runs the file wholesale there
# (exactly-once, INV-5). Same two-guard reasoning as B-KLOC-merge.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B-PDIAG-merge / B-PDIAG-all: swept add under DF_VERIFY_ROLE=merge, and under --scope all -> no selective PDIAG leaf ---"
git -C "$FIX_B" checkout -q -b task-branch
mkdir -p "$FIX_B/crates/reify-eval/src"
printf 'x\n' > "$FIX_B/crates/reify-eval/src/pdiag_probe.rs"
git -C "$FIX_B" add crates/reify-eval/src/pdiag_probe.rs
git -C "$FIX_B" commit -q -m "task changes"
_PDIAG_PLAN_MERGE="$(cd "$FIX_B" && DF_VERIFY_ROLE=merge bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
_PDIAG_PLAN_ALL="$(cd "$FIX_B" && bash scripts/verify.sh all --profile debug --scope all --include-infra --print-plan 2>/dev/null)" || true
PLAN_OUT="$(cd "$FIX_B" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_B" checkout -q main
git -C "$FIX_B" branch -q -D task-branch
rm -f "$FIX_B/crates/reify-eval/src/pdiag_probe.rs"
assert "B-PDIAG-merge-vacuity: the SAME branch under plain --scope branch DOES emit the PDIAG leaf" \
    plan_has "$_PDIAG_LEAF"
assert "B-PDIAG-merge: scope=all in plan header (DF_VERIFY_ROLE=merge forces full scope)" \
    plan_match "$_PDIAG_PLAN_MERGE" 'scope=all'
assert "B-PDIAG-merge: selective PDIAG leaf ABSENT (run_all.sh owns it wholesale at the merge tier)" \
    refute plan_match "$_PDIAG_PLAN_MERGE" "$_PDIAG_LEAF"
assert "B-PDIAG-all: selective PDIAG leaf ABSENT under --scope all" \
    refute plan_match "$_PDIAG_PLAN_ALL" "$_PDIAG_LEAF"

# ===========================================================================
# B-PDOCCOVER-* scenarios (task #7987): the branch-scope PDOCCOVER ratchet
# selector, select_pdoccover_ratchet in scripts/verify.sh — the twin of the
# B-PDIAG-* block above, on the same two fixtures (FIX_B for adds, FIX_MOD for
# the diff-status vectors).
# ===========================================================================
echo ""
echo "=== Branch-scope PDOCCOVER ratchet selector (task #7987 B-PDOCCOVER-* scenarios) ==="
_PDOCCOVER_LEAF='tests/infra/test_reify_audit_pdoccover\.sh'

# ---------------------------------------------------------------------------
# Scenario PDOCCOVER-DRIFT: verify.sh's pdoccover_input_path is a DERIVED COPY
# of the four things the PDOCCOVER scanner reads: UNITS_PATH, is_chunk_path
# (CHUNKS_PREFIX plus its .md suffix), in_oracle_scope's starts_with/ends_with
# pairs, and BASELINE_PATH. Each is a literal in the Rust, so — unlike
# PDIAG-DRIFT, which must replay is_swept_path's unit-test corpus because its
# segment rules cannot be scraped — the DEFINITIONS themselves are re-derived
# on every run and each derived root is probed through the selector. A literal
# that changes in the Rust moves the probes with no edit here.
#
# A root (the chunk corpus, each oracle pair) gets a NESTED positive, pinning
# that the bash glob crosses `/` the way starts_with does, and a wrong-suffix
# `.orig` negative that reds a copy which dropped the suffix. UNITS_PATH and
# BASELINE_PATH are exact paths: the positive pins that the selector accepts the
# path, the `.orig` negative that it is not a prefix. UNITS_PATH has no arm of
# its own in pdoccover_input_path (units.rs is an in_oracle_scope path), so its
# positive is what reds if the census file ever leaves the oracle roots.
#
# The derivations never fail on a miss (this suite runs under set -e +
# pipefail, where a grep that finds nothing would abort the whole file): a
# scrape that finds nothing reds the non-vacuity asserts instead.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PDOCCOVER-DRIFT: every PDOCCOVER input re-derived from the Rust source, probed through the branch-scope selector ---"
_PDOC_RS="$REPO_ROOT/crates/reify-audit/src/pdoccover.rs"
_PDOC_BL_RS="$REPO_ROOT/crates/reify-audit/src/pdoccover_baseline.rs"
_PDOC_UNITS="$(sed -n 's/^pub const UNITS_PATH: &str = "\([^"]*\)";$/\1/p' "$_PDOC_RS")"
_PDOC_CHUNKS_PREFIX="$(sed -n 's/^pub const CHUNKS_PREFIX: &str = "\([^"]*\)";$/\1/p' "$_PDOC_RS")"
_PDOC_BASELINE="$(sed -n 's/^pub const BASELINE_PATH: &str = "\([^"]*\)";$/\1/p' "$_PDOC_BL_RS")"
# Requiring the literal CHUNKS_PREFIX ties the suffix to the prefix derived above.
_PDOC_CHUNK_SUFFIX="$(sed -n '/^fn is_chunk_path(/,/^}/p' "$_PDOC_RS" \
    | sed -n 's/.*starts_with(CHUNKS_PREFIX) && path\.ends_with("\([^"]*\)").*/\1/p')"
_PDOC_ORACLE_BODY="$(sed -n '/^fn in_oracle_scope(/,/^}/p' "$_PDOC_RS")"
# One "<prefix> <suffix>" line per starts_with/ends_with pair.
_PDOC_ORACLE_PAIRS="$(printf '%s\n' "$_PDOC_ORACLE_BODY" \
    | sed -n 's/.*starts_with("\([^"]*\)") && path\.ends_with("\([^"]*\)").*/\1 \2/p')"
_PDOC_ORACLE_STARTS="$(printf '%s\n' "$_PDOC_ORACLE_BODY" | awk '{ n += gsub(/starts_with\(/, "&") } END { print n + 0 }')"
_PDOC_ORACLE_READ="$(printf '%s\n' "$_PDOC_ORACLE_PAIRS" | awk 'NF { n++ } END { print n + 0 }')"
assert "PDOCCOVER-DRIFT: derived UNITS_PATH is NON-EMPTY (the census probes are not vacuous)" \
    test -n "$_PDOC_UNITS"
assert "PDOCCOVER-DRIFT: derived CHUNKS_PREFIX is NON-EMPTY (the chunk probes are not vacuous)" \
    test -n "$_PDOC_CHUNKS_PREFIX"
assert "PDOCCOVER-DRIFT: derived is_chunk_path suffix is NON-EMPTY (the chunk probes are not vacuous)" \
    test -n "$_PDOC_CHUNK_SUFFIX"
assert "PDOCCOVER-DRIFT: derived BASELINE_PATH is NON-EMPTY (the ledger probes are not vacuous)" \
    test -n "$_PDOC_BASELINE"
assert "PDOCCOVER-DRIFT: derived in_oracle_scope pair list is NON-EMPTY (the oracle probes are not vacuous)" \
    test -n "$_PDOC_ORACLE_PAIRS"
# Completeness of the scrape itself: every starts_with( in in_oracle_scope's
# body must be a pair the sed above reads. A pair reformatted across lines would
# otherwise drop a root from the probe set while every floor above stays green.
assert "PDOCCOVER-DRIFT: every starts_with( in in_oracle_scope is a pair the scraper reads ($_PDOC_ORACLE_READ of $_PDOC_ORACLE_STARTS)" \
    [ "$_PDOC_ORACLE_STARTS" -eq "$_PDOC_ORACLE_READ" ]

# Roots: "<Rust symbol> <prefix> <suffix>", the chunk corpus then each oracle pair.
_PDOC_ROOTS="$(printf 'is_chunk_path %s %s\n' "$_PDOC_CHUNKS_PREFIX" "$_PDOC_CHUNK_SUFFIX"
    printf '%s\n' "$_PDOC_ORACLE_PAIRS" | sed 's/^/in_oracle_scope /')"
while read -r _pdoc_symbol _pdoc_prefix _pdoc_suffix; do
    [ -n "$_pdoc_prefix" ] || continue
    plan_for_branch "${_pdoc_prefix}pdoccover_drift/probe${_pdoc_suffix}"
    assert "PDOCCOVER-DRIFT: ${_pdoc_prefix}pdoccover_drift/probe${_pdoc_suffix} (nested under an $_pdoc_symbol root) -> PDOCCOVER leaf emitted" \
        plan_has "$_PDOCCOVER_LEAF"
    plan_for_branch "${_pdoc_prefix}pdoccover_drift_probe${_pdoc_suffix}.orig"
    assert "PDOCCOVER-DRIFT: ${_pdoc_prefix}pdoccover_drift_probe${_pdoc_suffix}.orig (wrong suffix under an $_pdoc_symbol root) -> NO PDOCCOVER leaf" \
        plan_lacks "$_PDOCCOVER_LEAF"
done <<< "$_PDOC_ROOTS"

while read -r _pdoc_symbol _pdoc_exact; do
    [ -n "$_pdoc_exact" ] || continue
    plan_for_branch "$_pdoc_exact"
    assert "PDOCCOVER-DRIFT: $_pdoc_exact ($_pdoc_symbol, an exact path) -> PDOCCOVER leaf emitted" \
        plan_has "$_PDOCCOVER_LEAF"
    plan_for_branch "${_pdoc_exact}.orig"
    assert "PDOCCOVER-DRIFT: ${_pdoc_exact}.orig -> NO PDOCCOVER leaf ($_pdoc_symbol is an exact path, not a prefix)" \
        plan_lacks "$_PDOCCOVER_LEAF"
done <<< "UNITS_PATH $_PDOC_UNITS"$'\n'"BASELINE_PATH $_PDOC_BASELINE"

# ---------------------------------------------------------------------------
# Scenario B-PDOCCOVER-*: the diff-status and scope boundaries the DRIFT probes
# do not reach. Every plan_for_branch capture there is an ADD, so the MODIFY,
# DELETE and RENAME vectors are pinned here on FIX_MOD, whose merge-base
# already carries a seeded chunk, oracle file and baseline.
#
# The DELETE and RENAME scenarios are where PDOCCOVER's selector DIVERGES from
# PDIAG's (B-PDIAG-del asserts the leaf is ABSENT, because a PDIAG delete can
# only yield a Medium OrphanRow): every status on a PDOCCOVER input can red the
# gate, so a deletion, and a rename out of the corpus, must emit the leaf.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B-PDOCCOVER-mod: MODIFY of a chunk (crates/reify-mcp/src/tools/chunks/pdoccover_probe.md) -> PDOCCOVER leaf emitted ---"
plan_for_branch_modify crates/reify-mcp/src/tools/chunks/pdoccover_probe.md
assert "B-PDOCCOVER-mod: plan contains test_reify_audit_pdoccover.sh (an edited chunk can drop a documented name or add a fabricated one)" \
    plan_has "$_PDOCCOVER_LEAF"

echo ""
echo "--- Scenario B-PDOCCOVER-del-chunk: DELETE of a chunk -> PDOCCOVER leaf emitted (the names only it documented become undocumented-name debt) ---"
plan_for_branch_delete crates/reify-mcp/src/tools/chunks/pdoccover_probe.md
assert "B-PDOCCOVER-del-chunk: plan contains test_reify_audit_pdoccover.sh (a deleted chunk orphans the names only it documented — undocumented-name, High — and stales its <chunk>:<name> ledger rows)" \
    plan_has "$_PDOCCOVER_LEAF"

echo ""
echo "--- Scenario B-PDOCCOVER-del-oracle: DELETE of an oracle-scope file -> PDOCCOVER leaf emitted (a chunk call it alone vouched for becomes fabricated-name debt) ---"
plan_for_branch_delete crates/reify-compiler/src/pdoccover_probe.rs
assert "B-PDOCCOVER-del-oracle: plan contains test_reify_audit_pdoccover.sh (a deleted literal un-vouches a chunk call — fabricated-name, High)" \
    plan_has "$_PDOCCOVER_LEAF"

echo ""
echo "--- Scenario B-PDOCCOVER-del-baseline: DELETE of the ledger -> PDOCCOVER leaf emitted (every accepted debt row becomes new debt) ---"
plan_for_branch_delete crates/reify-audit/pdoccover-baseline.txt
assert "B-PDOCCOVER-del-baseline: plan contains test_reify_audit_pdoccover.sh (with the ledger gone every baselined debt row is new debt)" \
    plan_has "$_PDOCCOVER_LEAF"

echo ""
echo "--- Scenario B-PDOCCOVER-rename-out: a chunk RENAMED out of the corpus -> PDOCCOVER leaf emitted (only its D side carries the trigger) ---"
# The root argument is a NON-input file and the destination (docs/) is outside
# the input set, so the only PDOCCOVER trace in the diff is the chunk's own D
# side. That pins BOTH D-inclusion and --no-renames: without --no-renames the
# entry is an R whose --name-only destination is docs/pdoccover_probe.md.
plan_for_branch_rename crates/reify-mcp/src/tools/chunks/pdoccover_probe.md docs/pdoccover_probe.md \
    crates/reify-eval/tests/foo.rs '// touched'
assert "B-PDOCCOVER-rename-out: plan contains test_reify_audit_pdoccover.sh (a chunk moved out of the corpus leaves the names only it documented undocumented)" \
    plan_has "$_PDOCCOVER_LEAF"

echo ""
echo "--- Scenario B-PDOCCOVER-neg: a non-chunk .rs in the chunk corpus's crate -> NO PDOCCOVER leaf ---"
plan_for_branch crates/reify-mcp/src/tools/pdoccover_probe.rs
assert "B-PDOCCOVER-neg: crates/reify-mcp/src/tools/*.rs (same crate as the chunks, not a chunk) -> plan LACKS test_reify_audit_pdoccover.sh" \
    plan_lacks "$_PDOCCOVER_LEAF"

echo ""
echo "--- Scenario B-PDOCCOVER-staged: a staged chunk -> NO PDOCCOVER leaf (the selector is branch-scope only) ---"
plan_for staged crates/reify-mcp/src/tools/chunks/pdoccover_probe.md
assert "B-PDOCCOVER-staged: plan LACKS test_reify_audit_pdoccover.sh" \
    plan_lacks "$_PDOCCOVER_LEAF"

# ---------------------------------------------------------------------------
# Scenario B-PDOCCOVER-merge / B-PDOCCOVER-all: no SELECTIVE PDOCCOVER leaf
# under the merge role or --scope all — run_all.sh runs the file wholesale there
# (exactly-once, INV-5). Same two-guard reasoning as B-PDIAG-merge.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B-PDOCCOVER-merge / B-PDOCCOVER-all: chunk add under DF_VERIFY_ROLE=merge, and under --scope all -> no selective PDOCCOVER leaf ---"
git -C "$FIX_B" checkout -q -b task-branch
mkdir -p "$FIX_B/crates/reify-mcp/src/tools/chunks"
printf 'x\n' > "$FIX_B/crates/reify-mcp/src/tools/chunks/pdoccover_merge_probe.md"
git -C "$FIX_B" add crates/reify-mcp/src/tools/chunks/pdoccover_merge_probe.md
git -C "$FIX_B" commit -q -m "task changes"
_PDOCCOVER_PLAN_MERGE="$(cd "$FIX_B" && DF_VERIFY_ROLE=merge bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
_PDOCCOVER_PLAN_ALL="$(cd "$FIX_B" && bash scripts/verify.sh all --profile debug --scope all --include-infra --print-plan 2>/dev/null)" || true
PLAN_OUT="$(cd "$FIX_B" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_B" checkout -q main
git -C "$FIX_B" branch -q -D task-branch
rm -f "$FIX_B/crates/reify-mcp/src/tools/chunks/pdoccover_merge_probe.md"
assert "B-PDOCCOVER-merge-vacuity: the SAME branch under plain --scope branch DOES emit the PDOCCOVER leaf" \
    plan_has "$_PDOCCOVER_LEAF"
assert "B-PDOCCOVER-merge: scope=all in plan header (DF_VERIFY_ROLE=merge forces full scope)" \
    plan_match "$_PDOCCOVER_PLAN_MERGE" 'scope=all'
assert "B-PDOCCOVER-merge: selective PDOCCOVER leaf ABSENT (run_all.sh owns it wholesale at the merge tier)" \
    refute plan_match "$_PDOCCOVER_PLAN_MERGE" "$_PDOCCOVER_LEAF"
assert "B-PDOCCOVER-all: selective PDOCCOVER leaf ABSENT under --scope all" \
    refute plan_match "$_PDOCCOVER_PLAN_ALL" "$_PDOCCOVER_LEAF"

# ===========================================================================
# DEL-* scenarios (task 5140): scope classification must be deletion-aware.
# verify.sh derives its changed-file list with `git diff --diff-filter=ACMR`
# at both scope sites (:718 branch, :725 staged) — ACMR silently omits
# Deleted (D) paths, so a branch/stage whose ONLY change deletes a file is
# invisible to decide_scope. A D-status diff requires the file to already
# exist at the diff base, so each scenario seeds its artifact into the
# fixture's committed base via make_branch_fixture, then deletes it on a
# task-branch (branch scope) / stages its removal (staged scope). Dedicated
# inline fixtures (FIX_B5/FIX_C5 idiom), left dirty and reclaimed by the
# EXIT trap.
#
# Every scenario in this block requires the ACMRD diff-filter: a filter
# without D drops the deletion from `_files`, so decide_scope classifies
# nothing (RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0) and the scenario reds. That
# includes DEL-crate-branch's companion REIFY_AFFECTED_CRATES_OVERRIDE
# measurement (narrowing is unreachable while RUN_RUST=0) and DEL-occt-branch
# (locks the gate=1-via-deletion outcome alongside DEL-crate-branch's gate=0
# case).
# ===========================================================================
echo ""
echo "=== Deletion-aware scope classification (task 5140 DEL-* scenarios) ==="

# ---------------------------------------------------------------------------
# Scenario DEL-crate-branch: deleting a non-OCCT crate file on a branch is
# still classified into scope. Locks the :718 branch-diff site.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario DEL-crate-branch: delete crates/reify-doc file on branch -> still classified ---"
FIX_DEL_CRATE=""
make_branch_fixture FIX_DEL_CRATE
# Seed the artifact into the committed base on `main` — a Deleted-status diff
# requires the file to already exist at $_MERGE_BASE.
mkdir -p "$FIX_DEL_CRATE/crates/reify-doc/src"
printf 'x\n' > "$FIX_DEL_CRATE/crates/reify-doc/src/lib.rs"
git -C "$FIX_DEL_CRATE" add crates/reify-doc/src/lib.rs
git -C "$FIX_DEL_CRATE" commit -q -m "seed reify-doc"
git -C "$FIX_DEL_CRATE" checkout -q -b task-branch
git -C "$FIX_DEL_CRATE" rm -q crates/reify-doc/src/lib.rs
git -C "$FIX_DEL_CRATE" commit -q -m "delete reify-doc"
PLAN_DEL_CRATE="$(cd "$FIX_DEL_CRATE" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
# Companion measurement on the SAME committed deletion, captured before
# fixture cleanup below: with REIFY_AFFECTED_CRATES_OVERRIDE set, this
# non-global crate deletion DOES narrow (NARROW_ACTIVE=1, affected=<crate>,
# not ALL). The override bypasses affected_crates() entirely
# (verify.sh:845-847), so this does NOT exercise affected_crates' C4
# short-circuit on the module's `is_global` fact (scripts/
# reify_path_attribution.py) — it exists only to prove the ALL-vs-narrowed
# distinction is reachable in this suite at all. Without an override, every
# real call into affected_crates() in this workspace-less fixture fails wide
# to ALL (`cargo metadata` has no workspace to inspect — the C5 fallback), so
# DEL-global-branch's "affected=ALL" below can't by itself distinguish the
# deliberate `is_global` short-circuit from that fixture-wide fallback. This
# companion shows narrowing IS achievable for the identical
# deleted-non-OCCT-crate input, which is what makes DEL-global-branch's
# "deleted global defeats narrowing" claim meaningful.
PLAN_DEL_CRATE_NARROWED="$(cd "$FIX_DEL_CRATE" && REIFY_AFFECTED_CRATES_OVERRIDE="reify-doc" bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_DEL_CRATE" checkout -q main
git -C "$FIX_DEL_CRATE" branch -q -D task-branch
# FIX_DEL_CRATE left dirty; cleaned up by the EXIT trap via _TMPDIRS.
assert "DEL-crate-branch: scope=branch reported in plan header" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=branch"' _ "$PLAN_DEL_CRATE"
assert "DEL-crate-branch: RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0 (deleted non-OCCT crate classified)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0"' _ "$PLAN_DEL_CRATE"
assert "DEL-crate-branch/override: NARROW_ACTIVE=1 affected=reify-doc (non-global deletion narrows when override set)" \
    bash -c 'printf "%s\n" "$1" | grep -q "NARROW_ACTIVE=1 affected=reify-doc"' _ "$PLAN_DEL_CRATE_NARROWED"

# ---------------------------------------------------------------------------
# Scenario DEL-occt-branch: deleting an OCCT-touching crate file on a branch
# still routes through decide_scope's `crates/*` case and sets the
# conservative OCCT gate (RUN_OCCT_GATE=1). Contrasts with DEL-crate-branch
# above (non-OCCT crate deletion -> RUN_OCCT_GATE=0): classification is
# diff-filter-agnostic once ACMRD lets the deleted path reach decide_scope,
# so a deletion under a declared OCCT crate (occt-touching-crates.txt) must
# still gate exactly like an Added/Modified change would (Scenario B6).
# Locks the :718 branch-diff site for the gate=1-via-deletion outcome.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario DEL-occt-branch: delete crates/reify-eval file on branch -> gate=1 ---"
FIX_DEL_OCCT=""
make_branch_fixture FIX_DEL_OCCT
# Seed the artifact into the committed base on `main` — a Deleted-status diff
# requires the file to already exist at $_MERGE_BASE.
mkdir -p "$FIX_DEL_OCCT/crates/reify-eval/src"
printf 'x\n' > "$FIX_DEL_OCCT/crates/reify-eval/src/lib.rs"
git -C "$FIX_DEL_OCCT" add crates/reify-eval/src/lib.rs
git -C "$FIX_DEL_OCCT" commit -q -m "seed reify-eval"
git -C "$FIX_DEL_OCCT" checkout -q -b task-branch
git -C "$FIX_DEL_OCCT" rm -q crates/reify-eval/src/lib.rs
git -C "$FIX_DEL_OCCT" commit -q -m "delete reify-eval"
PLAN_DEL_OCCT="$(cd "$FIX_DEL_OCCT" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_DEL_OCCT" checkout -q main
git -C "$FIX_DEL_OCCT" branch -q -D task-branch
# FIX_DEL_OCCT left dirty; cleaned up by the EXIT trap via _TMPDIRS.
assert "DEL-occt-branch: RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 (deleted OCCT-touching crate forces gate)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_DEL_OCCT"

# ---------------------------------------------------------------------------
# Scenario DEL-global-branch: deleting a workspace-global (Cargo.lock) on a
# branch hits decide_scope's conservative-gate case AND forces affected=ALL
# in Phase-2 narrowing. Locks the :718 branch-diff site.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario DEL-global-branch: delete Cargo.lock on branch -> conservative gate + affected=ALL ---"
FIX_DEL_GLOBAL=""
make_branch_fixture FIX_DEL_GLOBAL
printf '# lockfile\n' > "$FIX_DEL_GLOBAL/Cargo.lock"
git -C "$FIX_DEL_GLOBAL" add Cargo.lock
git -C "$FIX_DEL_GLOBAL" commit -q -m "seed Cargo.lock"
git -C "$FIX_DEL_GLOBAL" checkout -q -b task-branch
git -C "$FIX_DEL_GLOBAL" rm -q Cargo.lock
git -C "$FIX_DEL_GLOBAL" commit -q -m "delete Cargo.lock"
PLAN_DEL_GLOBAL="$(cd "$FIX_DEL_GLOBAL" && bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_DEL_GLOBAL" checkout -q main
git -C "$FIX_DEL_GLOBAL" branch -q -D task-branch
# FIX_DEL_GLOBAL left dirty; cleaned up by the EXIT trap via _TMPDIRS.
assert "DEL-global-branch: RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 (deleted workspace-global -> conservative gate)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_DEL_GLOBAL"
assert "DEL-global-branch: NARROW_ACTIVE=0 affected=ALL (deleted global defeats narrowing)" \
    bash -c 'printf "%s\n" "$1" | grep -q "NARROW_ACTIVE=0 affected=ALL"' _ "$PLAN_DEL_GLOBAL"

# ---------------------------------------------------------------------------
# Scenario DEL-crate-staged: staging the deletion of a non-OCCT crate file
# (index-vs-HEAD = D) is still classified into scope. Locks the :725 staged
# site.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario DEL-crate-staged: stage deletion of crates/reify-doc file -> still classified ---"
FIX_DEL_STAGED=""
make_branch_fixture FIX_DEL_STAGED
mkdir -p "$FIX_DEL_STAGED/crates/reify-doc/src"
printf 'x\n' > "$FIX_DEL_STAGED/crates/reify-doc/src/lib.rs"
git -C "$FIX_DEL_STAGED" add crates/reify-doc/src/lib.rs
git -C "$FIX_DEL_STAGED" commit -q -m "seed reify-doc"
git -C "$FIX_DEL_STAGED" rm -q crates/reify-doc/src/lib.rs
PLAN_DEL_STAGED="$(cd "$FIX_DEL_STAGED" && bash scripts/verify.sh all --profile debug --scope staged --include-infra --print-plan 2>/dev/null)" || true
# FIX_DEL_STAGED left dirty (deletion staged, uncommitted); cleaned up by the
# EXIT trap via _TMPDIRS.
assert "DEL-crate-staged: RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0 (staged deletion of non-OCCT crate classified)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0"' _ "$PLAN_DEL_STAGED"

# ===========================================================================
# Branch-scope narrowing scenarios: REIFY_AFFECTED_CRATES_OVERRIDE drives
# -p flag wiring for clippy, nextest tail, and cargo check.
# ===========================================================================

# ---------------------------------------------------------------------------
# Scenario B2-narrow: non-OCCT branch + override -> -p flags, no --workspace
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B2-narrow: branch + override -> narrowed -p flags ---"
plan_for_branch_narrowed "reify-doc reify-ir" crates/reify-doc/src/lib.rs
assert "B2-narrow: PLAN_OUT non-empty (verify.sh exited OK)" \
    bash -c '[ -n "$1" ]' _ "$PLAN_OUT"
assert "B2-narrow: PLAN_OUT_NARROW_TC non-empty (typecheck plan exited OK)" \
    bash -c '[ -n "$1" ]' _ "$PLAN_OUT_NARROW_TC"
# action=all: clippy must use -p flags, NOT --workspace
assert "B2-narrow/all: clippy has -p reify-doc" \
    bash -c 'printf "%s\n" "$1" | grep -q "cargo clippy.*-p reify-doc"' _ "$PLAN_OUT"
assert "B2-narrow/all: clippy has -p reify-ir" \
    bash -c 'printf "%s\n" "$1" | grep -q "cargo clippy.*-p reify-ir"' _ "$PLAN_OUT"
assert "B2-narrow/all: clippy LACKS --workspace" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo clippy --workspace"' _ "$PLAN_OUT"
# action=all: nextest tail must use -p flag, NOT --workspace
assert "B2-narrow/all: nextest tail has -p reify-doc" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) .*-p reify-doc"' _ "$PLAN_OUT"
assert "B2-narrow/all: nextest tail LACKS --workspace" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) --workspace"' _ "$PLAN_OUT"
# action=typecheck: cargo check must use -p flag, NOT --workspace
assert "B2-narrow/typecheck: cargo check has -p reify-doc" \
    bash -c 'printf "%s\n" "$1" | grep -q "cargo check .*-p reify-doc"' _ "$PLAN_OUT_NARROW_TC"
assert "B2-narrow/typecheck: cargo check LACKS --workspace" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo check --workspace"' _ "$PLAN_OUT_NARROW_TC"

# ---------------------------------------------------------------------------
# Scenario Intersect/C3: non-OCCT change but OCCT in override -> gated fires
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario Intersect/C3: non-OCCT change, OCCT in override -> gated pass fires ---"
# changed=crates/reify-doc/src/lib.rs -> RUN_OCCT_GATE=0 from scope decision.
# But override includes reify-eval (OCCT) -> affected ∩ OCCT non-empty -> gate runs.
plan_for_branch_narrowed "reify-doc reify-eval" crates/reify-doc/src/lib.rs
assert "Intersect/C3: PLAN_OUT non-empty (verify.sh exited OK)" \
    bash -c '[ -n "$1" ]' _ "$PLAN_OUT"
assert "Intersect/C3: RUN_OCCT_GATE=0 from changed file (reify-doc is non-OCCT)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "Intersect/C3: no cargo-test-occt-gated.sh in plan (task 4451: OCCT folded into nextest pool)" \
    bash -c '! printf "%s\n" "$1" | grep -q "cargo-test-occt-gated\.sh"' _ "$PLAN_OUT"
# Same runner-agnostic convention as the plan_has/plan_lacks asserts above
# (task 5604): the `grep -qE` bodies below also match the
# `cargo (test|nextest run)` alternation, because the tokens they check
# (-p <crate>, --workspace, --release) are emitted identically by verify.sh's
# nextest and cargo-test branches. These sites were already `grep -qE`, so
# only the pattern changed — no BRE/ERE switch was needed.
assert "Intersect/C3: nextest pass has -p reify-eval (OCCT crate in narrowed nextest pass, task 4451)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) .*-p reify-eval"' _ "$PLAN_OUT"
assert "Intersect/C3: nextest pass LACKS reify-kernel-occt (only affected ∩ OCCT, not full OCCT set)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) .*-p reify-kernel-occt"' _ "$PLAN_OUT"
assert "Intersect/C3: nextest tail has -p reify-doc" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) .*-p reify-doc"' _ "$PLAN_OUT"
assert "Intersect/C3: nextest tail LACKS --workspace (narrowed to affected set)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) --workspace"' _ "$PLAN_OUT"

# ---------------------------------------------------------------------------
# Scenario C1-guard: scope=all + override -> --workspace preserved, override ignored
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario C1-guard: scope=all + override -> --workspace kept (C1 contract) ---"
FIX_C1=""
make_branch_fixture FIX_C1
git -C "$FIX_C1" checkout -q -b task-branch
mkdir -p "$FIX_C1/crates/reify-doc/src"
printf 'x\n' > "$FIX_C1/crates/reify-doc/src/lib.rs"
git -C "$FIX_C1" add crates
git -C "$FIX_C1" commit -q -m "task changes"
PLAN_C1="$(cd "$FIX_C1" && REIFY_AFFECTED_CRATES_OVERRIDE="reify-doc reify-ir" bash scripts/verify.sh all --profile debug --scope all --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_C1" checkout -q main
git -C "$FIX_C1" branch -q -D task-branch
assert "C1-guard: PLAN_C1 non-empty (verify.sh exited OK)" \
    bash -c '[ -n "$1" ]' _ "$PLAN_C1"
assert "C1-guard: clippy keeps --workspace (override ignored for scope=all)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo clippy --workspace"' _ "$PLAN_C1"
assert "C1-guard: ungated tail keeps --workspace (override ignored for scope=all)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) --workspace"' _ "$PLAN_C1"
assert "C1-guard: NO affected -p reify-doc in clippy (override ignored for scope=all)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo clippy.*-p reify-doc"' _ "$PLAN_C1"

# ===========================================================================
# B7 and B9 scenarios:
#   B7: branch, Cargo.lock changed -> affected_crates returns ALL (C4 path-match)
#       -> no narrowing, --workspace kept. Regression guard.
#   B9-default: staged without --narrow -> --workspace preserved (current behavior).
#       Regression guard.
#   B9-narrowed: staged + --narrow + override -> narrowed -p flags.
# ===========================================================================

# ---------------------------------------------------------------------------
# Scenario B7: branch, Cargo.lock -> ALL fallback, --workspace preserved
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B7: branch Cargo.lock -> affected=ALL, --workspace preserved ---"
plan_for_branch Cargo.lock
assert "B7/Cargo.lock: PLAN_OUT non-empty (verify.sh exited OK)" \
    bash -c '[ -n "$1" ]' _ "$PLAN_OUT"
assert "B7/Cargo.lock: clippy keeps --workspace (affected=ALL, no narrowing)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo clippy --workspace"' _ "$PLAN_OUT"
assert "B7/Cargo.lock: ungated tail keeps --workspace (affected=ALL, no narrowing)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) --workspace"' _ "$PLAN_OUT"
assert "B7/Cargo.lock: NO affected -p narrowing (affected=ALL, no narrowing)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo clippy.*-p reify-"' _ "$PLAN_OUT"

# ---------------------------------------------------------------------------
# Scenario B9-default: staged without --narrow -> current --workspace behavior
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B9-default: staged without --narrow -> --workspace preserved ---"
plan_for staged crates/reify-doc/src/lib.rs
assert "B9-default: NARROW_ACTIVE=0 (coupling invariant — clippy & nextest --workspace both derive from this single global)" \
    test "$(plan_narrow_active "$PLAN_OUT")" = "0"
assert "B9-default: nextest workspace pass keeps --workspace (staged, no --narrow flag, task 4451)" \
    plan_has 'cargo (test|nextest run) --workspace'
assert "B9-default: nextest workspace pass has NO --exclude (OCCT folded in, task 4451)" \
    plan_lacks 'cargo (test|nextest run) --workspace.*--exclude'
assert "B9-default: clippy keeps --workspace (staged, no --narrow flag)" \
    plan_has 'cargo clippy --workspace'

# ---------------------------------------------------------------------------
# Scenario B9-narrowed: staged + --narrow + override -> narrowed -p flags
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario B9-narrowed: staged --narrow + override -> narrowed -p flags ---"
plan_for_staged_narrowed "reify-doc reify-ir" crates/reify-doc/src/lib.rs
assert "B9-narrowed: PLAN_OUT non-empty (verify.sh exited OK)" \
    bash -c '[ -n "$1" ]' _ "$PLAN_OUT"
assert "B9-narrowed: PLAN_OUT_NARROW_TC non-empty (typecheck plan exited OK)" \
    bash -c '[ -n "$1" ]' _ "$PLAN_OUT_NARROW_TC"
assert "B9-narrowed/all: clippy has -p reify-doc" \
    bash -c 'printf "%s\n" "$1" | grep -q "cargo clippy.*-p reify-doc"' _ "$PLAN_OUT"
assert "B9-narrowed/all: clippy LACKS --workspace" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo clippy --workspace"' _ "$PLAN_OUT"
assert "B9-narrowed/all: nextest tail has -p reify-doc" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) .*-p reify-doc"' _ "$PLAN_OUT"
assert "B9-narrowed/all: nextest tail LACKS --workspace" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) --workspace"' _ "$PLAN_OUT"
assert "B9-narrowed/typecheck: cargo check has -p reify-doc" \
    bash -c 'printf "%s\n" "$1" | grep -q "cargo check .*-p reify-doc"' _ "$PLAN_OUT_NARROW_TC"
assert "B9-narrowed/typecheck: cargo check LACKS --workspace" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo check --workspace"' _ "$PLAN_OUT_NARROW_TC"

# ===========================================================================
# Merge-gate contract guard (T2 / PRD §4 B5+B6, contract C2)
#
# MG-* labels follow PRD §4 table labels; they are DISTINCT from the file's
# pre-existing local B4/B5/B6 labels (which cover unrelated branch-scope
# cases and already diverge from the PRD §4 table labels).
# ===========================================================================
echo ""
echo "=== Merge-gate contract guard (T2 / contract C2) ==="

# ---------------------------------------------------------------------------
# Scenario MG-B6a: role=merge defeats active narrowing
# ---------------------------------------------------------------------------
# Fixture: resolvable local main, no MERGE_HEAD — the ONLY path to scope=all
# is the new role-guard. REIFY_AFFECTED_CRATES_OVERRIDE is set to prove the
# guard defeats active branch-diff narrowing (the strongest form of the
# invariant: would-be-narrowed plan is forced back to full --workspace).
echo ""
echo "--- Scenario MG-B6a: role=merge + --scope branch + override -> scope=all forced, narrowing defeated ---"
FIX_MG_B6A=""
make_branch_fixture FIX_MG_B6A
git -C "$FIX_MG_B6A" checkout -q -b task-branch
mkdir -p "$FIX_MG_B6A/crates/reify-doc/src"
printf 'x\n' > "$FIX_MG_B6A/crates/reify-doc/src/lib.rs"
git -C "$FIX_MG_B6A" add crates
git -C "$FIX_MG_B6A" commit -q -m "task changes"
PLAN_MG_B6A="$(cd "$FIX_MG_B6A" && DF_VERIFY_ROLE=merge REIFY_AFFECTED_CRATES_OVERRIDE="reify-doc reify-ir" bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_MG_B6A" checkout -q main
git -C "$FIX_MG_B6A" branch -q -D task-branch
assert "MG-B6a: scope=all in plan header (role=merge forces full scope)" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=all"' _ "$PLAN_MG_B6A"
assert "MG-B6a: RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 (forced scope=all -> full workspace)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_MG_B6A"
assert "MG-B6a: clippy keeps --workspace (override narrowing defeated by role-guard)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo clippy --workspace"' _ "$PLAN_MG_B6A"
assert "MG-B6a: ungated tail keeps --workspace (override narrowing defeated by role-guard)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) --workspace"' _ "$PLAN_MG_B6A"
# Same #6391 hardening as MG-B5: assert the absence ON THE NARROWING AXIS rather
# than blanket-forbidding a crate name anywhere in the plan. Behaviour-preserving
# here (a --profile debug merge-gate plan has no ` -p ` on the axis at all), but
# it removes the twin landmine — MG-B6a was latently safe only because
# --profile debug emits no release-sensitivity pass.
#
# Non-vacuity lower bound, carried over from MG-B5 (#6391): an ABSENCE assertion
# over a FILTERED line subset is worthless if the filter matches nothing. Without
# it, a plan_is_narrowing_axis_line model gone stale for the --profile debug shape
# (say a new flag on the clippy/check/nextest lines tripping the ` --release` or
# `--features gui` exclusion) would empty the subset and silently retire the guard
# below, with every assertion still green. MG-B6a's --workspace assertions above
# mitigate but do not cover this: they are whole-plan greps and never exercise the
# classifier. >= 2 (clippy + debug nextest) is a lower bound, not an exact count,
# so adding a narrowable command cannot false-RED it.
assert "MG-B6a: narrowing axis non-empty (clippy + debug nextest present — the absence assertion below cannot go vacuous)" \
    test "$(plan_narrowing_axis_count "$PLAN_MG_B6A")" -ge 2
assert "MG-B6a: narrowing axis carries NO -p selector at all (override narrowing defeated by role-guard)" \
    refute plan_narrowing_axis_match "$PLAN_MG_B6A" " -p reify-"

# ---------------------------------------------------------------------------
# Scenario MG-B6b: role=merge force is unconditional
# ---------------------------------------------------------------------------
# Docs-only branch => scope=branch classifies RUN_RUST=0 RUN_GUI=0 -> empty
# plan. With the role-guard, SCOPE is forced to all before decide_scope,
# so the plan becomes the full workspace: RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1.
echo ""
echo "--- Scenario MG-B6b: role=merge + --scope branch on docs-only branch -> unconditional scope=all ---"
FIX_MG_B6B=""
make_branch_fixture FIX_MG_B6B
git -C "$FIX_MG_B6B" checkout -q -b task-branch
mkdir -p "$FIX_MG_B6B/docs"
printf 'x\n' > "$FIX_MG_B6B/docs/note.md"
git -C "$FIX_MG_B6B" add docs
git -C "$FIX_MG_B6B" commit -q -m "task changes"
PLAN_MG_B6B="$(cd "$FIX_MG_B6B" && DF_VERIFY_ROLE=merge bash scripts/verify.sh all --profile debug --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_MG_B6B" checkout -q main
git -C "$FIX_MG_B6B" branch -q -D task-branch
assert "MG-B6b: scope=all in plan header (docs-only branch forced to full scope)" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=all"' _ "$PLAN_MG_B6B"
assert "MG-B6b: RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 (forced full scope, not empty docs plan)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_MG_B6B"

# ---------------------------------------------------------------------------
# Scenario MG-B5: merge gate full; no narrowing ON THE NARROWING AXIS
# ---------------------------------------------------------------------------
# role=merge + --profile both + --scope all: scope=all ignores the override
# (C1 contract: no branch-diff narrowing). The assertions below are AXIS-AWARE
# and SENTINEL-FREE (#6391): they scope WHICH LINES are examined rather than
# which crate name is forbidden.
#
# The NARROWING AXIS is the three verify.sh $AFFECTED_ALL_FLAGS construction
# sites — see plan_is_narrowing_axis_line in tests/infra/plan_capture_lib.sh for
# the definition and the site anchors (single source of truth; not restated
# here). Under scope=all those sites emit `--workspace`, so the whole contract
# is "the narrowing axis carries NO ` -p ` selector at all" — a statement no
# crate name appears in, and that no crate joining any declared list can break.
#
# WHY IT IS NOT A BLANKET GREP. --profile both legitimately emits ` -p <crate>`
# on axes the override does NOT narrow: the release-sensitivity nextest pass, the
# fixed `-p reify-gui --features gui` lines, and the fixed
# `cargo build --release -p reify-audit/-p reify-cli` pre-builds. The pre-#6391
# assertion was a whole-plan `! grep -qE " -p <sentinel>"`, which conflated
# "appeared VIA the narrowing axis" with "appeared AT ALL" and could only be kept
# green by choosing a sentinel crate that was on none of those axes.
#
# WHY THAT SENTINEL RULE WAS NEVER DURABLE. Release-sensitivity is GREP-DERIVED,
# not declared-by-hand: `release_sensitive_set` (scripts/release-scope-lib.sh)
# scans crates/ for `#[cfg_attr(debug_assertions, ignore`, `cfg(not(debug_assertions))`
# and `cfg!(debug_assertions)`. ANY crate can therefore become release-sensitive
# as an ordinary side effect of someone writing a release-only test — which is
# exactly what happened to the old sentinel reify-ir, and is part of why task 5166
# sat in infra-hold 2026-07-20 -> 2026-08-20. A rule of the form "pick a crate on
# neither list" can be invalidated by an unrelated commit; scoping by axis cannot.
#
# The override is now `reify-doc reify-ir` and reify-ir is DELIBERATELY a crate
# that IS release-sensitive today (scripts/release-sensitive-crates.txt): its
# ` -p reify-ir` on the release pass is expected, permitted, and no longer
# confusable with a narrowing leak. That retires the old SENTINEL REQUIREMENT
# outright rather than re-parameterising it.
#
# STILL-LIVE TRAP for any FUTURE prefix-based rework: ` -p reify-doc` is a string
# PREFIX of ` -p reify-doc-build`, so a per-crate pattern would need an explicit
# end anchor. The axis-scoped form below sidesteps this by scoping which LINES
# are grepped instead of tightening the pattern — do not reintroduce a per-crate
# grep here without solving the prefix problem first. MG-B5-control below is the
# one place a per-crate pattern IS unavoidable (its job is "THESE override crates
# reached the axis", which cannot be said crate-agnostically); it solves the trap
# with an explicit `( |$)` end anchor — see its header before copying its shape.
#
# Non-vacuity and classifier drift are covered by Scenario MG-B5-control below,
# which reruns the SAME fixture and SAME override with only the role/scope varied.
echo ""
echo "--- Scenario MG-B5: merge gate full (both profiles); off-axis -p permitted, narrowing axis carries none (regression guard) ---"
FIX_MG_B5=""
make_branch_fixture FIX_MG_B5
git -C "$FIX_MG_B5" checkout -q -b task-branch
mkdir -p "$FIX_MG_B5/crates/reify-doc/src"
printf 'x\n' > "$FIX_MG_B5/crates/reify-doc/src/lib.rs"
git -C "$FIX_MG_B5" add crates
git -C "$FIX_MG_B5" commit -q -m "task changes"
# (the file-level REIFY_RELEASE_DELTA_SKIP=0 export near the top of this file
# keeps this capture's release-pass-present assertion below hermetic against
# the ambient knob)
PLAN_MG_B5="$(cd "$FIX_MG_B5" && DF_VERIFY_ROLE=merge REIFY_AFFECTED_CRATES_OVERRIDE="reify-doc reify-ir" bash scripts/verify.sh all --profile both --scope all --include-infra --print-plan 2>/dev/null)" || true
# MG-B5-control (see the scenario below): the SAME fixture and the SAME
# override, captured here because --scope branch needs task-branch still
# checked out, and the branch restore immediately below deletes it. Exactly ONE
# variable differs from the capture above: NO DF_VERIFY_ROLE=merge, so the role-guard
# that MG-B6a/MG-B6b prove forces scope=all is not armed and narrowing
# engages. --profile both is retained so the release-sensitivity pass is
# present in the control too — that is what makes its off-axis drift guard
# meaningful.
PLAN_MG_B5_CONTROL="$(cd "$FIX_MG_B5" && REIFY_AFFECTED_CRATES_OVERRIDE="reify-doc reify-ir" bash scripts/verify.sh all --profile both --scope branch --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_MG_B5" checkout -q main
git -C "$FIX_MG_B5" branch -q -D task-branch
assert "MG-B5: scope=all in plan header" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=all"' _ "$PLAN_MG_B5"
assert "MG-B5: clippy keeps --workspace (scope=all ignores override, C1 contract)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo clippy --workspace"' _ "$PLAN_MG_B5"
assert "MG-B5: nextest debug tail keeps --workspace (task 4451: OCCT folded in, no --exclude)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) --workspace"' _ "$PLAN_MG_B5"
assert "MG-B5: nextest --workspace pass has NO --exclude (task 4451: OCCT in pool)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) --workspace.*--exclude"' _ "$PLAN_MG_B5"
# Lower bound, not an exact count: the absence assertion that follows is
# worthless if the axis filter matches nothing. >= 2 (clippy + debug nextest)
# so a future added narrowable command cannot false-RED this.
assert "MG-B5: narrowing axis non-empty (clippy + debug nextest present — absence assertion cannot go vacuous)" \
    test "$(plan_narrowing_axis_count "$PLAN_MG_B5")" -ge 2
assert "MG-B5: narrowing axis carries NO -p selector at all (scope=all -> --workspace; C1 no branch-diff narrowing)" \
    refute plan_narrowing_axis_match "$PLAN_MG_B5" " -p reify-"
assert "MG-B5: plan DOES carry -p selectors off the narrowing axis (release-sensitivity + fixed reify-audit/reify-cli/gui-feature axes) — permitted, and what the pre-6391 blanket grep wrongly forbade" \
    plan_offaxis_match "$PLAN_MG_B5" " -p reify-"
assert "MG-B5: no cargo-test-occt-gated.sh in plan (task 4451: OCCT folded into nextest pool)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "cargo-test-occt-gated\.sh"' _ "$PLAN_MG_B5"
assert "MG-B5: release-sensitivity pass present with -p reify- (permitted axis: release scope)" \
    bash -c 'printf "%s\n" "$1" | grep -qE "cargo (test|nextest run) .*-p reify-.*--release"' _ "$PLAN_MG_B5"

# ---------------------------------------------------------------------------
# Scenario MG-B5-control: the non-vacuity + classifier-drift control for MG-B5
# ---------------------------------------------------------------------------
# MG-B5 proves an ABSENCE on the narrowing axis. An absence assertion is worth
# nothing if the axis filter matches no lines, or if the override's crates could
# never have reached the plan in the first place. This scenario is the positive
# control: it runs the SAME fixture with the SAME override and varies exactly one
# thing — the merge role / scope — so narrowing actually engages and the very
# same ` -p ` selectors MG-B5 asserts are absent show up on the very same axis.
#
# (Scenario B2-narrow above used to serve as that control for reify-ir. It no
# longer covers MG-B5's override, and being a separate fixture with a different
# profile it was never a single-variable control for it.)
#
# The last assertion is the load-bearing one: plan_is_narrowing_axis_line
# (tests/infra/plan_capture_lib.sh) encodes a MODEL of verify.sh's three
# $AFFECTED_ALL_FLAGS sites, and a model can go stale. reify-doc is on neither
# declared list (occt-touching-crates.txt, release-sensitive-crates.txt) and on
# no fixed axis, so under an active override it can ONLY reach the plan via
# narrowing. Finding it OFF the axis therefore means verify.sh grew a narrowing
# site the classifier does not recognise — which would silently turn MG-B5's
# absence assertion vacuous. This is the behavioural guard that stops that
# (#6391); it is what MG-B5 and plan_is_narrowing_axis_line's header both point
# at instead of trusting a comment.
echo ""
echo "--- Scenario MG-B5-control: same fixture + same override, narrowing ACTIVE -> the axis DOES carry the override's -p (non-vacuity control) ---"
assert "MG-B5-control: PLAN_MG_B5_CONTROL non-empty (verify.sh exited OK)" \
    bash -c '[ -n "$1" ]' _ "$PLAN_MG_B5_CONTROL"
assert "MG-B5-control: NARROW_ACTIVE=1 (narrowing really engaged — the -p presence below is not accidental)" \
    test "$(plan_narrow_active "$PLAN_MG_B5_CONTROL")" = "1"
assert "MG-B5-control: narrowing axis LACKS --workspace (it was narrowed, not left full)" \
    refute plan_narrowing_axis_match "$PLAN_MG_B5_CONTROL" "--workspace"
# THE PREFIX ANCHOR, and why these three patterns carry `( |$)` while MG-B5's
# do not. MG-B5 scopes by AXIS and greps the crate-agnostic " -p reify-", so no
# crate name is load-bearing there. This control cannot do that — its whole job
# is "THESE override crates reached the axis", so it must name them, which walks
# straight back into the prefix trap MG-B5's header flags: ` -p reify-doc` is a
# string PREFIX of ` -p reify-doc-build`, and crates/reify-doc-build is a real
# crate in this workspace. Unanchored, an off-axis ` -p reify-doc-build` (which
# reify-doc-build would acquire on the release-sensitivity pass the moment anyone
# writes a release-only test in it — release sensitivity is GREP-derived, see
# MG-B5's header) would satisfy the drift guard's pattern and false-RED this
# scenario for a reason having nothing to do with classifier drift. That is the
# 2026-07-20 -> 2026-08-20 infra-hold failure mode #6391 exists to retire, so it
# is closed here rather than left to be rediscovered.
#
# `( |$)` is the anchor because plan_narrowing_axis_match / plan_offaxis_match
# apply `[[ =~ ]]` PER LINE, so `$` binds to end-of-line, not end-of-dump. The
# ` -p reify-ir` case takes the same anchor for consistency: it has no prefix
# sibling today, but that is a fact about the current crate list, not a contract.
assert "MG-B5-control: narrowing axis HAS -p reify-doc (the override DOES reach the axis — MG-B5's absence assertion is not vacuous)" \
    plan_narrowing_axis_match "$PLAN_MG_B5_CONTROL" ' -p reify-doc( |$)'
assert "MG-B5-control: narrowing axis HAS -p reify-ir (same override; a release-sensitive crate reaches the axis when narrowing is active)" \
    plan_narrowing_axis_match "$PLAN_MG_B5_CONTROL" ' -p reify-ir( |$)'
assert "MG-B5-control: NO -p reify-doc off the narrowing axis (classifier drift guard — reify-doc is on neither declared list and on no fixed axis, so an off-axis hit means verify.sh grew a narrowing site plan_is_narrowing_axis_line does not recognise)" \
    refute plan_offaxis_match "$PLAN_MG_B5_CONTROL" ' -p reify-doc( |$)'

# ---------------------------------------------------------------------------
# Scenario MG-hook: pre-merge-commit hook drift guard
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario MG-hook: pre-merge-commit invokes verify.sh --scope all, not --scope branch/staged (drift guard) ---"
assert "MG-hook: pre-merge-commit calls verify.sh with --scope all" \
    grep -qE 'verify\.sh.*--scope all' "$REPO_ROOT/hooks/pre-merge-commit"
assert "MG-hook: pre-merge-commit does NOT pass --scope branch or --scope staged" \
    bash -c '! grep -qE "verify\.sh.*--scope (branch|staged)" "$1"' _ "$REPO_ROOT/hooks/pre-merge-commit"

# ---------------------------------------------------------------------------
# Scenario PT-CTRL-MERGE: DF_VERIFY_ROLE=merge -> the selective ptodo leaf is
# ABSENT (INV-5 exactly-one, task 5125/6817). Reuses the inline merge-role
# capture idiom established by MG-B6a/MG-B6b/MG-B5 above (make_branch_fixture
# + commit on a branch + a bare `DF_VERIFY_ROLE=merge ... --print-plan`
# capture) rather than a new helper. role=merge forces --scope all before
# decide_scope even runs (contract C2), so CHANGED_FILES_RAW stays "" and
# select_cheap_ptodo_gate's own `[ "$SCOPE" = "staged" ]` guard already
# no-ops; the selective-infra emission block is ALSO unconditionally
# suppressed under DF_VERIFY_ROLE=merge (verify.sh's add_tool site). Either
# mechanism alone would suffice; this scenario just pins the observable
# result — a selective copy here would double-run the ratchet the full
# run_all.sh pool already runs wholesale at merge.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario PT-CTRL-MERGE: role=merge + --scope staged requested -> scope=all forced, selective ptodo leaf ABSENT (control, INV-5) ---"
FIX_PT_MERGE=""
make_branch_fixture FIX_PT_MERGE
git -C "$FIX_PT_MERGE" checkout -q -b task-branch
mkdir -p "$FIX_PT_MERGE/tests/prd-gate/fixtures"
printf 'x\n' > "$FIX_PT_MERGE/tests/prd-gate/fixtures/new_prd_fixture.ri"
git -C "$FIX_PT_MERGE" add tests/prd-gate/fixtures/new_prd_fixture.ri
git -C "$FIX_PT_MERGE" commit -q -m "task changes"
PLAN_PT_MERGE="$(cd "$FIX_PT_MERGE" && DF_VERIFY_ROLE=merge bash scripts/verify.sh all --profile debug --scope staged --include-infra --print-plan 2>/dev/null)" || true
git -C "$FIX_PT_MERGE" checkout -q main
git -C "$FIX_PT_MERGE" branch -q -D task-branch
assert "PT-CTRL-MERGE: scope=all in plan header (role=merge forces full scope even though --scope staged was requested)" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=all"' _ "$PLAN_PT_MERGE"
assert "PT-CTRL-MERGE: plan lacks the selective ptodo leaf (INV-5 exactly-one — the full run_all.sh pool already runs test_reify_audit_ptodo.sh wholesale at merge; a selective copy would double-run it)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "tests/infra/test_reify_audit_ptodo\.sh"' _ "$PLAN_PT_MERGE"

# ===========================================================================
# Background-gate contract guard (task 5210, mirrors T2/C2 for
# DF_VERIFY_ROLE=background — a main-tip integrity sweep must never narrow)
# ===========================================================================
echo ""
echo "=== Background-gate contract guard (task 5210) ==="

# ---------------------------------------------------------------------------
# Scenario BG-B6b: role=background defeats an attempted --scope branch
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario BG-B6b: role=background + --scope branch on changed-crate branch -> unconditional scope=all ---"
FIX_BG_B6B=""
make_branch_fixture FIX_BG_B6B
git -C "$FIX_BG_B6B" checkout -q -b task-branch
mkdir -p "$FIX_BG_B6B/crates/reify-doc/src"
printf 'x\n' > "$FIX_BG_B6B/crates/reify-doc/src/lib.rs"
git -C "$FIX_BG_B6B" add crates
git -C "$FIX_BG_B6B" commit -q -m "task changes"
PLAN_BG_B6B="$(cd "$FIX_BG_B6B" && DF_VERIFY_ROLE=background bash scripts/verify.sh all --profile both --scope branch --print-plan 2>/dev/null)" || true
git -C "$FIX_BG_B6B" checkout -q main
git -C "$FIX_BG_B6B" branch -q -D task-branch
assert "BG-B6b: scope=all in plan header (background forces full scope despite --scope branch)" \
    bash -c 'printf "%s\n" "$1" | grep -q "scope=all"' _ "$PLAN_BG_B6B"
assert "BG-B6b: RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 (forced full scope, not a narrowed branch plan)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1"' _ "$PLAN_BG_B6B"

# ===========================================================================
# VS-* scenarios: selective infra test injection (task 4523)
#
# When a task-level verify (--scope branch, NO --include-infra) detects that a
# verify-pipeline artifact listed in scripts/verify-pipeline-infra-tests.txt
# was changed, build_plan() must emit a guarded for-loop that runs the
# artifact's infra test glob via `timeout ... bash` BEFORE cargo test poles.
#
# VS-pos:      verify.sh change -> selective loop present
# VS-coverage: glob covers both incident-named guards
# VS-neg:      non-artifact change -> no selective loop
# ===========================================================================
echo ""
echo "=== Selective infra injection (task 4523 VS-* scenarios) ==="

# FIX_VS — branch fixture for VS-pos.  make_branch_fixture now copies the map.
FIX_VS=""
make_branch_fixture FIX_VS

# ---------------------------------------------------------------------------
# Scenario VS-pos: verify.sh change (no --include-infra) -> selective infra loop
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario VS-pos: scripts/verify.sh changed -> selective infra loop in plan ---"
plan_for_vs_change
assert "VS-pos: plan contains test_verify_*.sh glob literal" \
    plan_has 'tests/infra/test_verify_\*\.sh'
assert "VS-pos: plan contains timeout+bash invocation for infra tests" \
    plan_has 'test_verify.*timeout.*bash'

# ---------------------------------------------------------------------------
# Scenario VS-coverage: glob expands to include both incident-named guards
# Pure filesystem lock; no plan generation involved.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario VS-coverage: glob tests/infra/test_verify_*.sh covers incident guards ---"
assert "VS-coverage: test_verify_gui_feature_check.sh exists under glob" \
    test -f "$REPO_ROOT/tests/infra/test_verify_gui_feature_check.sh"
assert "VS-coverage: test_verify_throughput.sh exists under glob" \
    test -f "$REPO_ROOT/tests/infra/test_verify_throughput.sh"

# ---------------------------------------------------------------------------
# Scenario VS-neg: non-artifact change (no --include-infra) -> NO selective loop
# Negative control: an unmapped change must emit no selective loop.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario VS-neg: crates/reify-doc change -> NO selective infra loop (no --include-infra) ---"
FIX_VS_NEG=""
make_branch_fixture FIX_VS_NEG
git -C "$FIX_VS_NEG" checkout -q -b task-branch
mkdir -p "$FIX_VS_NEG/crates/reify-doc/src"
printf 'x\n' > "$FIX_VS_NEG/crates/reify-doc/src/lib.rs"
git -C "$FIX_VS_NEG" add crates
git -C "$FIX_VS_NEG" commit -q -m "task changes"
PLAN_VS_NEG="$(cd "$FIX_VS_NEG" && bash scripts/verify.sh all --profile debug --scope branch --print-plan 2>/dev/null)" || true
git -C "$FIX_VS_NEG" checkout -q main
git -C "$FIX_VS_NEG" branch -q -D task-branch
assert "VS-neg: plan lacks test_verify_*.sh glob (reify-doc not in artifact map)" \
    bash -c '! printf "%s\n" "$1" | grep -qE "tests/infra/test_verify_\*\.sh"' _ "$PLAN_VS_NEG"

# ---------------------------------------------------------------------------
# Scenario VS-incl: verify.sh change WITH --include-infra (role=task) ->
# wholesale run_all.sh ABSENT (task 5125: full pool suite moved to the merge
# tier), selective test_verify_*.sh loop PRESENT instead (no double-run;
# exactly-one: {full pool, selective infra}).
# A verify.sh that re-gates run_all.sh on INCLUDE_INFRA at task tier inverts
# both assertions (run_all.sh present, selective loop absent).
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario VS-incl: verify.sh change + --include-infra (role=task) -> run_all.sh ABSENT, selective loop PRESENT ---"

plan_for_vs_change_incl
assert "VS-incl: wholesale run_all.sh ABSENT (role=task; full pool moved to merge tier, task 5125)" \
    plan_lacks 'tests/infra/run_all\.sh'
assert "VS-incl: selective test_verify_*.sh loop PRESENT (role=task pole; no double-run)" \
    plan_has 'tests/infra/test_verify_\*\.sh'

# ===========================================================================
# VS-map-* scenarios: task 5125 broadened verify-pipeline-infra-tests.txt
# coverage. Each changes (or creates) one newly-mapped artifact on a fresh
# task-branch (role=task, --scope branch, NO --include-infra) and asserts its
# selective glob is selected. The negative control for "unmapped artifact ->
# no selection" is already established by Scenario VS-neg above; these
# scenarios only need the positive per-row assertion.
#
# Dropping one of these rows from scripts/verify-pipeline-infra-tests.txt
# makes select_infra_tests() select nothing for that artifact, and its
# scenario reds.
# ===========================================================================
echo ""
echo "=== VS-map-* scenarios: broadened infra-map coverage (task 5125) ==="

echo ""
echo "--- Scenario VS-map-occt: scripts/occt-scope-lib.sh changed -> test_verify_*.sh selected ---"
plan_for_vs_map_append scripts/occt-scope-lib.sh
assert "VS-map-occt: plan contains test_verify_*.sh glob literal" \
    plan_has 'tests/infra/test_verify_\*\.sh'

echo ""
echo "--- Scenario VS-map-affected: scripts/affected-crates-lib.sh changed -> test_verify_*.sh selected ---"
plan_for_vs_map_append scripts/affected-crates-lib.sh
assert "VS-map-affected: plan contains test_verify_*.sh glob literal" \
    plan_has 'tests/infra/test_verify_\*\.sh'

echo ""
echo "--- Scenario VS-map-release: scripts/release-scope-lib.sh changed -> test_verify_*.sh selected ---"
plan_for_vs_map_append scripts/release-scope-lib.sh
assert "VS-map-release: plan contains test_verify_*.sh glob literal" \
    plan_has 'tests/infra/test_verify_\*\.sh'

# The attribution and closure home both bash libs above read (task 8662).
echo ""
echo "--- Scenario VS-map-attribution: scripts/reify_path_attribution.py changed -> its guarding suites selected ---"
plan_for_vs_map_append scripts/reify_path_attribution.py
assert "VS-map-attribution: plan contains tests/infra/test_affected_crates_lib.sh" \
    plan_has 'tests/infra/test_affected_crates_lib\.sh'
assert "VS-map-attribution: plan contains test_verify_*.sh glob literal" \
    plan_has 'tests/infra/test_verify_\*\.sh'

echo ""
echo "--- Scenario VS-map-cpuadmit: scripts/cpu-admit.sh changed -> test_verify_*.sh selected ---"
plan_for_vs_map_append scripts/cpu-admit.sh
assert "VS-map-cpuadmit: plan contains test_verify_*.sh glob literal" \
    plan_has 'tests/infra/test_verify_\*\.sh'
assert "VS-map-cpuadmit: plan also contains the dedicated test_cpu_admit.sh glob (review follow-up: plan-generation wiring coverage alone misses cpu-admit.sh's own PSI-admission behavior)" \
    plan_has 'tests/infra/test_cpu_admit\.sh'

echo ""
echo "--- Scenario VS-map-runall: tests/infra/run_all.sh created -> test_run_all*.sh selected ---"
plan_for_vs_map_new tests/infra/run_all.sh
assert "VS-map-runall: plan contains test_run_all*.sh glob literal" \
    plan_has 'tests/infra/test_run_all\*\.sh'

echo ""
echo "--- Scenario VS-map-land: scripts/land.sh created -> test_land_*.sh selected ---"
plan_for_vs_map_new scripts/land.sh
assert "VS-map-land: plan contains test_land_*.sh glob literal" \
    plan_has 'tests/infra/test_land_\*\.sh'

echo ""
echo "--- Scenario VS-map-premerge: hooks/pre-merge-commit created -> test_hooks_call_verify.sh selected ---"
plan_for_vs_map_new hooks/pre-merge-commit
assert "VS-map-premerge: plan contains test_hooks_call_verify.sh glob literal" \
    plan_has 'tests/infra/test_hooks_call_verify\.sh'

# ---------------------------------------------------------------------------
# VS-map-glob-resolve: drift-guard (task 5125 review). Every glob in
# scripts/verify-pipeline-infra-tests.txt must expand to >= 1 real
# tests/infra/*.sh file. A glob that matches zero files (rename, typo, or a
# map row added ahead of its test) silently drops per-task fail-fast
# coverage for whatever artifact maps to it -- exactly the failure mode this
# task's selective-infra tier exists to close, leaving only the merge-tier
# pool suite to catch the regression. Drives the REAL shipped map against
# the REAL tests/infra tree (no verify.sh invocation, no fixture needed --
# this is a static check of the map file's own promise). It guards against
# future drift.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario VS-map-glob-resolve: every verify-pipeline-infra-tests.txt glob expands to >= 1 real file (drift guard, task 5125 review) ---"
assert "VS-map-glob-resolve: all map globs resolve to at least one existing tests/infra file" \
    verify_pipeline_map_globs_resolve

# ===========================================================================
# DS-* scenarios: doc-sync infra-map citing-test subset (task 4955)
#
# scripts/verify-pipeline-infra-tests.txt maps doc-sync docs (task 4955's
# scripts/doc-sync-paths.txt entries) to their citing infra test. When a
# task-scope (staged) diff touches a mapped doc, select_infra_tests() must
# add that test's glob to SELECTED_INFRA_GLOBS -- and since the selective pole
# at verify.sh:1272 gates only on DO_TEST/SELECTED_INFRA_GLOBS/INCLUDE_INFRA
# (NOT on RUN_RUST), this fires even for a docs-only, RUN_RUST=0 change.
# Empirically validated pre-implementation (task 4955 plan analysis).
#
# DS-pos: staged doc-sync doc -> citing-test glob selected.
# DS-neg: staged unmapped doc -> no glob selected (control).
# ===========================================================================
echo ""
echo "=== Doc-sync infra-map citing-test subset (task 4955 DS-* scenarios) ==="

echo ""
echo "--- Scenario DS-pos: docs/notes/verify-pipeline-knobs.md staged -> citing infra test pole ---"
plan_for_noinfra staged docs/notes/verify-pipeline-knobs.md
assert "DS-pos: plan contains test_verify_compile_gate glob literal (citing test selected as fail-fast pole)" \
    plan_has 'test_verify_compile_gate'

echo ""
echo "--- Scenario DS-neg: docs/note.md (unmapped) staged -> no citing infra test pole (control) ---"
plan_for_noinfra staged docs/note.md
assert "DS-neg: plan lacks test_verify_compile_gate glob (unmapped doc, no selection)" \
    plan_lacks 'test_verify_compile_gate'

# ---------------------------------------------------------------------------
# Scenario GEC-* (task 6281): docs/gui-event-channels.md is policed by two
# automated consumers that both read it directly —
# scripts/check_event_inventory.sh and
# gui/src/__tests__/eventChannelConsumerCoverage.test.ts (RUN_GUI-gated,
# task 6236) — neither of which ran on a doc-only diff before this carve-out,
# since decide_scope's docs/*|*.md catch-all classified it as no-heavy-checks.
#
# GEC-pos pins the fix AND its outcome (review round 2 point 4): RUN_RUST=1
# alone would not prove check_event_inventory.sh runs (that leaf also needs
# INCLUDE_INFRA=1/DO_LINT=1) — and here it isn't even the mechanism in play,
# since the Rust-side consumer is reached via the infra-test map instead (see
# the decide_scope comment). GEC-neg/-neg2 are controls proving the carve-out
# stays narrow. GEC-RENAME (review round 2 point 2) pins the rename gap.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario GEC-pos: docs/gui-event-channels.md only -> RUN_RUST=0 RUN_GUI=1 (task 6281) ---"
plan_for staged docs/gui-event-channels.md
assert "GEC-pos: scope decision RUN_RUST=0 RUN_GUI=1 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=1 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"
assert "GEC-pos: Rust-side consumer selected via the infra-test map (independent of RUN_RUST)" \
    plan_has 'tests/infra/test_check_event_inventory.sh'
assert "GEC-pos: GUI npm block present (carries eventChannelConsumerCoverage.test.ts)" \
    plan_has 'cd gui &&'

echo ""
echo "--- Scenario GEC-neg: unrelated docs/*.md file -> stays no heavy checks (control) ---"
plan_for staged docs/some-other-doc.md
assert "GEC-neg: scope decision RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"

echo ""
echo "--- Scenario GEC-neg2: docs/gui-event-channels/solver-progress.md (per-channel spec page) -> stays no heavy checks (control) ---"
# Pins the "exact leaf, not docs/gui-event-channels/*" boundary the arm's
# comment claims: neither consumer reads the per-channel spec pages under
# docs/gui-event-channels/ (8 files today) — only prose cites them. A future
# widening to a `gui-event-channels*` glob would drag the full gate onto
# every one of those pages; this scenario only stays green while the
# carve-out is scoped to the single top-level doc.
plan_for staged docs/gui-event-channels/solver-progress.md
assert "GEC-neg2: scope decision RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=0 RUN_GUI=0 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"

# ---------------------------------------------------------------------------
# Scenario GEC-RENAME (task 6281 review round 2): a git mv of
# docs/gui-event-channels.md itself. `git diff --name-only` prints only a
# rename's DESTINATION (same measured behaviour as PG-RENAME above), so
# without decide_scope's rename-source recovery this falls through to the
# docs/*|*.md catch-all and skips both consumers — worse than the plain-edit
# gap this task closes, since check_event_inventory.sh hard-exits when
# docs/gui-event-channels.md goes missing.
#
# Needs its own fixture: a rename requires the source to exist at HEAD (see
# the PG-RENAME comment above for why this can't reuse the shared FIX).
# ---------------------------------------------------------------------------
FIX_GECR=""
make_fixture FIX_GECR
mkdir -p "$FIX_GECR/docs"
printf 'seed\n' > "$FIX_GECR/docs/gui-event-channels.md"
git -C "$FIX_GECR" add docs/gui-event-channels.md
git -C "$FIX_GECR" commit -q -m "seed GEC-RENAME source"

echo ""
echo "--- Scenario GEC-RENAME: git mv of docs/gui-event-channels.md -> RUN_RUST=1 RUN_GUI=1 (source recovered from the R entry) ---"
plan_for_gec_rename docs/gui-event-channels.md docs/gui-event-channels-v2.md
assert "GEC-RENAME: scope decision RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0 (rename source forces rust=1)" \
    bash -c 'printf "%s\n" "$1" | grep -q "RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0"' _ "$PLAN_OUT"

# ---------------------------------------------------------------------------
# EX-1 (task 7427): examples/**/*.ri keeps today's full classification.
#
# The examples/ tree gains a crate MAPPING on the affected_crates side (ALL ->
# the declared reader closure), but decide_scope's answer must not move: the
# corpus gates are compiled Rust tests (rust), gui/src/__tests__/
# reifyGrammarCorpusLedger.test.ts walks examples/ recursively (gui), and both
# reify-eval and reify-cli are declared OCCT-touching (gate). A control that
# pins the mapping as never-SUBTRACTING heavy checks.
# ---------------------------------------------------------------------------
echo ""
echo "--- Scenario EX-1: examples/*.ri staged -> RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 (control) ---"
plan_for staged examples/foo.ri
assert "EX-1: scope decision RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1'

echo ""
echo "--- Scenario EX-1n: NESTED examples/<dir>/*.ri staged -> same classification ---"
plan_for staged examples/auto/probe.ri
assert "EX-1n: scope decision RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 (case glob * spans /)" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1'

# ---------------------------------------------------------------------------
# GV-* (task 7427): the vitest lane is gated on the affected-crate closure.
#
# RUN_GUI = rust|gui made EVERY Rust change pay the full node lane — npm ci
# twice, tsc, and the whole vitest suite. tsc stays unconditional (the GUI
# consumes generated Rust->TS bindings, so any Rust change can break it), but
# vitest now runs only when something the frontend actually reads changed:
# a frontend-read path (GUI_PATH_SIGNAL), or an affected-crate closure that
# reaches reify-gui — the same predicate, one implementation, that task 6268's
# gui-feature nextest pass uses — or an explicit spec request (GV-9).
#
# The closure must be driven hermetically here: FIX_B has no cargo workspace,
# so `cargo metadata` always fails and affected_crates() always returns the ALL
# sentinel. plan_for_branch_env supplies REIFY_AFFECTED_CRATES_OVERRIDE.
# The two override values used below are pinned against the REAL repo by
# tests/infra/test_affected_crates_lib.sh (reify-doc's closure excludes
# reify-gui; reify-eval's includes it), so they cannot drift into fiction.
#
# The header field is APPENDED after RUN_OCCT_GATE, never inserted — the same
# convention scripts/verify.sh documents for the adjacent `closure=` field.
# Each assertion below matches the full RUN_RUST=… RUN_GUI=… RUN_OCCT_GATE=…
# RUN_GUI_VITEST=… run, so a reordering fails here too.
# ---------------------------------------------------------------------------

# The gui block's own inner chain, distinguished from the sidecar block's
# (which ends `npm run typecheck:test'`). The trailing quote is what pins
# "typecheck ran and nothing followed it".
_GUI_LANE_WITH_VITEST="cd gui && .*npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh'"
_GUI_LANE_TSC_ONLY="cd gui && .*npm ci && npm run typecheck'"

# The gui-FEATURE nextest pass — a different consumer of the SAME predicate, and
# the discriminating one.  The vitest lane has three routes into it
# (GUI_PATH_SIGNAL, the closure, an explicit spec request), so a RUN_GUI_VITEST
# assertion cannot isolate the closure arm; this pass has exactly one route and
# therefore can.  Used in BOTH directions across the suite — plan_lacks on GV-7's
# computed-empty closure, plan_has on GV-FAILWIDE-1/2's unavailable one — so
# neither reading can go vacuously green on a pattern that stopped matching.
_GUI_FEATURE_PASS="cargo (test|nextest run) .*-p reify-gui --features gui"

echo ""
echo "--- Scenario GV-1: crate OUTSIDE reify-gui's cone -> tsc yes, vitest NO ---"
plan_for_branch_env "REIFY_AFFECTED_CRATES_OVERRIDE=reify-cli reify-doc reify-doc-build reify-eval" \
    crates/reify-doc/src/lib.rs
assert "GV-1: RUN_GUI_VITEST=0 appended after RUN_OCCT_GATE (RUN_RUST=1 RUN_GUI=1 kept)" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0 RUN_GUI_VITEST=0'
assert "GV-1: gui typecheck still runs (generated bindings)" \
    plan_has "$_GUI_LANE_TSC_ONLY"
assert "GV-1: vitest skipped — no gui-vitest-run.sh anywhere in the plan" \
    plan_lacks 'gui-vitest-run.sh'

echo ""
echo "--- Scenario GV-2: crate INSIDE reify-gui's cone -> full npm ci && typecheck && test ---"
plan_for_branch_env "REIFY_AFFECTED_CRATES_OVERRIDE=reify-eval reify-gui reify-cli" \
    crates/reify-eval/src/lib.rs
assert "GV-2: RUN_GUI_VITEST=1 (reify-gui ∈ closure)" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 RUN_GUI_VITEST=1'
assert "GV-2: gui lane carries the full npm ci && typecheck && test chain" \
    plan_has "$_GUI_LANE_WITH_VITEST"

echo ""
echo "--- Scenario GV-3: frontend change, no Rust at all -> vitest runs ---"
plan_for_branch_env "" gui/src/App.tsx
assert "GV-3: RUN_RUST=0 RUN_GUI=1 RUN_GUI_VITEST=1 (a frontend-read path changed)" \
    _check_scope_header 'RUN_RUST=0 RUN_GUI=1 RUN_OCCT_GATE=0 RUN_GUI_VITEST=1'
assert "GV-3: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"

# The three fixtures above cover the SKIP decision and its two positive
# routes. GV-4..GV-8 cover the arms they do not reach — every one of which
# must come out RUNNING the lane, because the whole ladder fails open.

echo ""
echo "--- Scenario GV-4: C5 unmappable path (ALL sentinel) -> vitest runs ---"
plan_for_branch_env "" scripts/foo.sh
assert "GV-4: RUN_GUI_VITEST=1 — a widened closure can never SKIP the lane" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 RUN_GUI_VITEST=1'
assert "GV-4: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"

# GV-4b isolates what GV-4 cannot. An unmappable path also takes
# decide_scope's conservative `*)` catch-all, which sets GUI_PATH_SIGNAL=1 —
# so GV-4 would pass even if the closure arm were deleted outright. Pairing a
# crates/** path (GUI_PATH_SIGNAL=0) with a malformed knob routes the decision
# through closure_reaches_reify_gui's fail-wide arm and nothing else.
echo ""
echo "--- Scenario GV-4b: malformed closure knob + crates/** path -> fail WIDE to vitest ---"
plan_for_branch_env "REIFY_AFFECTED_CRATES_OVERRIDE=   " crates/reify-doc/src/lib.rs
assert "GV-4b: RUN_GUI_VITEST=1 — a whitespace-only knob is 'unavailable', not 'excludes reify-gui'" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0 RUN_GUI_VITEST=1'
assert "GV-4b: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"

echo ""
echo "--- Scenario GV-5a: --scope all -> vitest unconditional (C2) ---"
plan_for all crates/reify-doc/src/lib.rs
assert "GV-5a: RUN_GUI_VITEST=1 at scope=all — the merge gate never narrows" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 RUN_GUI_VITEST=1'
assert "GV-5a: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"

# The same crate GV-1 skips on. DF_VERIFY_ROLE=merge forces --scope all, so
# the merge gate keeps the lane even for a closure that excludes reify-gui —
# which is what makes a task-tier skip a LATENCY cost and never a coverage
# hole.
echo ""
echo "--- Scenario GV-5b: DF_VERIFY_ROLE=merge --scope branch (forced to all) -> vitest runs ---"
plan_for_branch_env "DF_VERIFY_ROLE=merge" crates/reify-doc/src/lib.rs
assert "GV-5b: RUN_GUI_VITEST=1 under the merge role" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 RUN_GUI_VITEST=1'
assert "GV-5b: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"

# GV-6 — task 6435 regression guard. The _GUI_COUPLED_RI_FIXTURES arm sets
# gui=1 for exactly one reason: to run the GUI grammar drift ledger for an
# edit to a fixture it pins. A narrowing that skipped vitest here would delete
# that task's whole coverage argument while leaving its RUN_GUI=1 assertion
# (PG-DRIFT-GUI, above) passing. Derived from the same ledger as PG-DRIFT-GUI,
# so it cannot drift from the real pin set. The pin must be GUI-ONLY (absent
# from PG-DRIFT's Rust-coupled set): a Rust-coupled pin classifies RUN_RUST=1,
# which is a different arm — and the first pin in sort order became one when
# task 6615 pinned adt_mirror_of_arm.ri.
echo ""
echo "--- Scenario GV-6: EXPECTED_CLEAN-pinned prd-gate fixture -> vitest runs (task 6435) ---"
_GV6_PIN="$(printf '%s\n' "$_PG_GUI_PINS" \
    | grep -vxF -f <(printf '%s\n' "$_PG_COUPLED") | head -1 || true)"
assert "GV-6: a pinned fixture was derived (guard is not vacuous)" \
    test -n "$_GV6_PIN"
plan_for staged "$_GV6_PIN"
assert "GV-6: $_GV6_PIN -> RUN_RUST=0 RUN_GUI=1 RUN_GUI_VITEST=1 (the ledger is the point of gui=1)" \
    _check_scope_header 'RUN_RUST=0 RUN_GUI=1 RUN_OCCT_GATE=0 RUN_GUI_VITEST=1'
assert "GV-6: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"

# GV-7 — task 6268's COMPUTED-EMPTY closure, and the one scenario that pins
# both halves of it at once. A tests/infra-only branch diff yields RUN_RUST=1
# from decide_scope's conservative catch-all but an EMPTY closure from
# affected-crates-lib's non-crate allowlist — and that emptiness was DERIVED
# from this run's own changed-file list, so it proves reify-gui is unaffected
# rather than merely failing to say. Cited, not restated: see
# closure_reaches_reify_gui's computed-empty arm.
#
# The two assertions go opposite ways ON PURPOSE, and the difference is
# derived, not incidental. The gui-FEATURE pass is narrowed AWAY: it has one
# route in, this predicate. The VITEST lane is value-preserved: decide_scope's
# `*)` catch-all sets `rust=1; gui=1; gate=1` together for tests/infra/*, so
# GUI_PATH_SIGNAL=1 carries it regardless of what the closure says. That is
# general, not a property of this fixture — a closure can only be
# computed-empty when every changed path is non-crate, and of those classes
# only tests/infra/* reaches RUN_RUST=1, via that same catch-all.
#
# The headline is a NEGATIVE (plan_lacks), so it gets an anti-vacuity control
# FIRST, the same discipline b11/b13/b15 keep in
# test_verify_gui_feature_test_pass.sh. plan_for_branch_env captures
# with `|| true` and asserts nothing itself, so on retry exhaustion PLAN_OUT can
# be a partial dump that still carries the preamble both the scope-header check
# and the vitest-lane grep live in — and then the one assertion pinning the
# COMPUTED-EMPTY arm at the branch tier would go green for the wrong reason.
# GV-FAILWIDE-2's plan_has on the same pattern guards pattern DRIFT, not
# truncation of THIS capture.
echo ""
echo "--- Scenario GV-7: tests/infra-only branch diff (computed-empty closure) -> vitest runs, gui-feature pass narrowed away ---"
plan_for_branch_env "" tests/infra/foo.sh
assert "GV-7: plan capture is complete (the plan_lacks below must not be satisfied by a truncated dump)" \
    plan_capture_complete "$PLAN_OUT"
assert "GV-7: RUN_GUI_VITEST=1 on a computed-empty closure (carried by GUI_PATH_SIGNAL, not the closure)" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 RUN_GUI_VITEST=1'
assert "GV-7: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"
# Positive control on the command BODY specifically: proves test passes were
# emitted at all, and simultaneously pins that a computed-empty closure does not
# activate narrowing for the other passes (NARROW_ACTIVE stays 0, so they keep
# --workspace).
assert "GV-7: the plan is a real full-workspace test plan (carries a --workspace test pass)" \
    plan_has 'cargo (test|nextest run) .*--workspace'
assert "GV-7: the gui-feature nextest pass IS narrowed away (a diff touching zero crates cannot reach reify-gui)" \
    plan_lacks "$_GUI_FEATURE_PASS"

echo ""
echo "--- Scenario GV-8: examples/*.ri branch diff -> vitest runs (grammar ledger reads examples/) ---"
plan_for_branch_env "" examples/foo.ri
assert "GV-8: RUN_GUI_VITEST=1 for a corpus edit" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 RUN_GUI_VITEST=1'
assert "GV-8: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"

# GV-9 — an explicit spec request is a third route into the lane. dark-factory
# forwards REIFY_GUI_RETRY_SPECS for a narrowed re-run; on GV-1's own fixture
# (a real closure that excludes reify-gui) the gate would otherwise drop them
# and report green having never run the specs it was asked to re-run. Unreachable
# today only because DF_VERIFY_ROLE=merge forces --scope all (GV-5b), i.e. the
# safety rested on an invariant enforced in another subsystem; this pins it here.
#
# Two env values are needed and plan_for_branch_env carries exactly one, so the
# specs ride the exported parent environment while the override takes the hook.
echo ""
echo "--- Scenario GV-9: REIFY_GUI_RETRY_SPECS on a closure that excludes reify-gui -> vitest runs the specs ---"
export REIFY_GUI_RETRY_SPECS="src/__tests__/foo.test.ts"
plan_for_branch_env "REIFY_AFFECTED_CRATES_OVERRIDE=reify-cli reify-doc reify-doc-build reify-eval" \
    crates/reify-doc/src/lib.rs
unset REIFY_GUI_RETRY_SPECS
assert "GV-9: RUN_GUI_VITEST=1 — a requested spec is never silently dropped" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=0 RUN_GUI_VITEST=1'
assert "GV-9: the gui lane forwards the requested spec, not a bare runner invocation" \
    plan_has "cd gui && .*npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh src/__tests__/foo\.test\.ts'"

# ---------------------------------------------------------------------------
# GV-FAILWIDE-* (task 7427): decide_scope's rename-source fail-wide returns.
#
# The rename-source recovery (task 5536) deliberately fails WIDE when its own
# `git diff --diff-filter=R` fails, rather than silently losing the source
# side of a renamed fixture. Those two returns are the only decide_scope exits
# GV-1..GV-8 never reach — every scenario above leaves decide_scope through
# its normal tail — so the widening tuple they set is untested, and the vitest
# gate reads a variable they never assign.
#
# Driven by a PATH shim that fails ONLY the exact `--diff-filter=R` argument
# and execs the real binary for everything else — notably the primary
# --diff-filter=ACMRD diff, which must keep succeeding for the run to reach
# the vitest gate at all. Same PATH-stub shape as test_seed_warm_lane.sh and
# test_warm_lane_pool.sh; the shim records each firing so a scenario that
# silently stopped triggering the arm fails instead of passing vacuously
# (both fixtures widen for other reasons too, so "vitest ran" alone is not
# evidence the fail-wide path was taken).
#
# Assert on RUN_GUI_VITEST=1, not merely "the run did not abort": an
# initializer-only fix would leave these returns at GUI_PATH_SIGNAL=0 and
# reach vitest only via closure_reaches_reify_gui's closure-unavailable arm.
# The emitted lane is what distinguishes a deliberate widening from that
# accident.
# ---------------------------------------------------------------------------
make_rename_diff_fail_shim

echo ""
echo "--- Scenario GV-FAILWIDE-1: staged rename-source diff fails -> widen, not abort ---"
rm -f "$_FW_FIRED" "$_FW_ERR"
_plan_for_staged_shimmed crates/reify-doc/src/lib.rs
assert "GV-FAILWIDE-1: the shim fired (the fail-wide return was actually taken)" \
    test -s "$_FW_FIRED"
assert "GV-FAILWIDE-1: the C5 WARNING is still printed" \
    bash -c 'grep -q "rename-source diff failed — failing WIDE" "$1"' _ "$_FW_ERR"
assert "GV-FAILWIDE-1: RUN_GUI_VITEST=1 — failing wide runs the whole lane" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 RUN_GUI_VITEST=1'
assert "GV-FAILWIDE-1: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"
# The load-bearing companion to GV-7, and the ONLY fixture that can be one.
# These returns set RUN_RUST=1 and leave CHANGED_FILES_RAW="" — the exact "no
# file list" shape that used to be indistinguishable from "a diff touching zero
# crates", and the reason the empty closure could not be tightened before task
# 6268. GV-7 narrows that shape away; this asserts THIS one still widens, so
# the two stayed distinguished rather than both collapsing to "narrow away".
#
# It discriminates where the RUN_GUI_VITEST assertion above cannot: those
# returns set GUI_PATH_SIGNAL=1 explicitly, so the vitest assertion would hold
# even if the closure arm were deleted outright. The gui-feature pass has no
# second route in — it is emitted ONLY via closure_reaches_reify_gui.
assert "GV-FAILWIDE-1: an UNAVAILABLE closure still emits the gui-feature pass (CHANGED_FILES_RAW='' is not proof of zero crates)" \
    plan_has "$_GUI_FEATURE_PASS"

# The branch twin. plan_for_branch_env's `env ${2:+"$2"}` hook (pre-1) carries
# the shim; its capture discards fd 2 by construction, so the WARNING-text
# assertion lives on the staged scenario above and the shim log is what proves
# this arm fired.
echo ""
echo "--- Scenario GV-FAILWIDE-2: branch rename-source diff fails -> widen, not abort ---"
rm -f "$_FW_FIRED"
plan_for_branch_env "PATH=$_FW_SHIM_DIR:$PATH" crates/reify-doc/src/lib.rs
assert "GV-FAILWIDE-2: the shim fired (the fail-wide return was actually taken)" \
    test -s "$_FW_FIRED"
assert "GV-FAILWIDE-2: RUN_GUI_VITEST=1 — failing wide runs the whole lane" \
    _check_scope_header 'RUN_RUST=1 RUN_GUI=1 RUN_OCCT_GATE=1 RUN_GUI_VITEST=1'
assert "GV-FAILWIDE-2: gui lane carries the vitest runner" \
    plan_has "$_GUI_LANE_WITH_VITEST"
assert "GV-FAILWIDE-2: an UNAVAILABLE closure still emits the gui-feature pass on the branch tier too" \
    plan_has "$_GUI_FEATURE_PASS"

test_summary
