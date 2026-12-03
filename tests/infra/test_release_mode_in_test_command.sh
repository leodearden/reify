#!/usr/bin/env bash
# Infrastructure test for task 1410.
# Validates that a release-mode cargo test pass exists so tests gated on
# #[cfg(not(debug_assertions))] (and the heavy release-only tests gated behind
# #[cfg_attr(debug_assertions, ignore)]) are exercised. Release coverage now
# lives at the MERGE GATE: per-task verify (dark-factory-orchestrator.yaml) runs --profile
# debug for fast feedback, while hooks/pre-merge-commit runs --profile both.
# Tests 1-5 below pin the release passes that `verify.sh … --profile both`
# emits (the profile the merge gate uses); Test 8 pins that the merge gate is
# in fact where --profile both is wired.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || { echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"; exit 1; }
source "$SCRIPT_DIR/test_helpers.sh"
[ -f "$SCRIPT_DIR/plan_capture_lib.sh" ] || { echo "ERROR: plan_capture_lib.sh not found at $SCRIPT_DIR/plan_capture_lib.sh"; exit 1; }
source "$SCRIPT_DIR/plan_capture_lib.sh"

echo "=== release-mode test_command tests ==="

# Canonical command lists from verify.sh --print-plan (the oracle the
# orchestrator calls since task 3766), not dark-factory-orchestrator.yaml directly. --scope
# all forces the full plan. Each RAW dump is captured and certified complete by
# plan_capture_lib.sh's capture_print_plan, then reduced to its command lines
# with plan_strip_comments (env lines dropped). Both
# runner spellings (cargo test / cargo nextest run) are accepted — under nextest
# the UNGATED tail drops `-- --test-threads=1` (nextest isolates per test), while
# the GATED OCCT passes keep it. So Test 3 below pins single-threaded release to
# the gated pass, where the OCCT serialization actually matters.
#
# NEXTEST-LESS HOST AUDIT (task 5604): this suite needs NO change. Every grep
# that names the test pass already uses the `cargo (test|nextest run)`
# alternation (Tests 1, 2, 4, 5), so nothing here hard-codes a runner and
# nothing goes RED when verify.sh falls back to `cargo test` (plan header
# nextest=0). Why the alternation is sound at all (verify.sh's two emission
# branches share their selector fragment): see the canonical "WHY THE FALLBACK
# IS SHAPE-IDENTICAL" block in tests/infra/test_verify_nextest_absent_suites.sh.
#
# Its one NEGATIVE assert over a nextest-spelled pattern — Test 5, "lint plan
# does NOT contain a '--release' test pass" — is not a vacuity risk either,
# and for a reason worth stating: it runs against LINT_PLAN_SEGS, and the lint
# plan carries no test pass under EITHER runner. So it is a genuine absence
# check about the lint plan's content, not an artefact of nextest being
# missing. (The vacuity class task 5604 fixed elsewhere is the opposite shape:
# a negative grep for a nextest-ONLY spelling run against the TEST plan, which
# passes for free once the runner changes.)
#
# Pinned mechanically by S8 in test_verify_nextest_absent_suites.sh (floor 9).
TEST_PLAN_FULL=""
LINT_PLAN_FULL=""
capture_print_plan TEST_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    bash "$REPO_ROOT/scripts/verify.sh" test --profile both --scope all --print-plan || true
capture_print_plan LINT_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    bash "$REPO_ROOT/scripts/verify.sh" lint --scope all --print-plan || true
TEST_PLAN_SEGS="$(plan_strip_comments "$TEST_PLAN_FULL")"
LINT_PLAN_SEGS="$(plan_strip_comments "$LINT_PLAN_FULL")"
export TEST_PLAN_SEGS LINT_PLAN_SEGS

# -- Test 0: the captures are COMPLETE, before any check consumes them ---------
echo ""
echo "--- Test 0: the verify.sh plan captures are complete ---"
assert "test plan capture is complete" plan_capture_complete "$TEST_PLAN_FULL"
assert "lint plan capture is complete" plan_capture_complete "$LINT_PLAN_FULL"

# -- Test 1: release pass exists -----------------------------------------------
echo ""
echo "--- Test 1: release workspace test pass present in the plan ---"

assert "plan contains a release test pass with -p-scoped crates (sensitivity-scoped, no --workspace)" \
    bash -c "printf '%s\n' \"\$TEST_PLAN_SEGS\" | grep -v 'cargo-test-occt-gated\.sh' | grep -qE 'cargo (test|nextest run).*--release'"

# -- Test 2: debug pass preserved ----------------------------------------------
echo ""
echo "--- Test 2: debug (non-release) workspace test pass preserved ---"

assert "plan contains a non-release 'cargo (test|nextest run) --workspace' pass" \
    bash -c "printf '%s\n' \"\$TEST_PLAN_SEGS\" | grep -E 'cargo (test|nextest run) --workspace' | grep -vq -- '--release'"

# -- Test 3: no gated OCCT pass (OCCT serialization via nextest occt group) ----
echo ""
echo "--- Test 3: no gated OCCT pass (task 4451: OCCT folded into nextest pool, serialized by occt group max-threads=24, env-driven) ---"

# Task 4451 folds OCCT into the nextest pool; the nextest occt test-group
# (max-threads=24, env-driven, default 24 — raised from 4 by task 4503/γ)
# bounds intra-run OCCT concurrency for memory/FD headroom.
# There is no longer a flock-gated `cargo test ... --release -- --test-threads=1`.
assert "plan: no cargo-test-occt-gated.sh invocation (OCCT folded into nextest pool, task 4451)" \
    bash -c "! printf '%s\n' \"\$TEST_PLAN_SEGS\" | grep -q 'cargo-test-occt-gated\.sh'"

# -- Test 4: ordering (release AFTER debug) ------------------------------------
echo ""
echo "--- Test 4: release pass appears after debug pass in the plan ---"

assert "ungated release pass appears after the ungated debug pass" \
    bash -c "
        DEBUG_IDX=\$(printf '%s\n' \"\$TEST_PLAN_SEGS\" | grep -nE 'cargo (test|nextest run) --workspace' | grep -v -- '--release' | head -1 | cut -d: -f1)
        RELEASE_IDX=\$(printf '%s\n' \"\$TEST_PLAN_SEGS\" | grep -nE 'cargo (test|nextest run)' | grep -v 'cargo-test-occt-gated\.sh' | grep -- '--release' | head -1 | cut -d: -f1)
        [ -n \"\$DEBUG_IDX\" ] && [ -n \"\$RELEASE_IDX\" ] && [ \"\$RELEASE_IDX\" -gt \"\$DEBUG_IDX\" ]
    "

# -- Test 5: release pass NOT in lint plan -------------------------------------
echo ""
echo "--- Test 5: no release test pass in the lint plan ---"

assert "lint plan does NOT contain a '--release' test pass" \
    bash -c "! printf '%s\n' \"\$LINT_PLAN_SEGS\" | grep -qE 'cargo (test|nextest run).*--release'"

# -- Test 6: sanity check — release-only test exists in workspace --------------
echo ""
echo "--- Test 6: at least one #[cfg(not(debug_assertions))] test exists ---"

assert "at least one .rs file in workspace contains #[cfg(not(debug_assertions))]" \
    grep -rq --exclude-dir=target --exclude-dir=.git --exclude-dir=node_modules '#\[cfg(not(debug_assertions))\]' "$REPO_ROOT" --include='*.rs'

# -- Test 7: structural self-check — Test 6 must use workspace-wide grep ---------
echo ""
echo "--- Test 7: Test 6 is path-agnostic (structural self-check) ---"

THIS_FILE="${BASH_SOURCE[0]}"

assert "Test 6 grep targets REPO_ROOT as sole path (no subdirectory)" \
    bash -c "grep -qE '^\s+grep -rq.*REPO_ROOT\"[[:space:]]' \"$THIS_FILE\""

assert "Test 6 uses workspace-wide recursive grep with --include flag" \
    bash -c "grep -qE '^\s+grep -rq.*REPO_ROOT.*--include=' \"$THIS_FILE\""

# -- Test 8: release coverage is pinned to the merge gate ------------------------
echo ""
echo "--- Test 8: hooks/pre-merge-commit carries --profile both (merge-gate release) ---"

# Release (and the heavy release-only tests) run at the merge boundary, not on
# every per-task iteration. Pin --profile both to the pre-merge-commit hook so
# this location can't silently regress to debug-only.
PRE_MERGE="$REPO_ROOT/hooks/pre-merge-commit"

assert "hooks/pre-merge-commit execs verify.sh all --profile both --scope all" \
    bash -c "grep -qE 'scripts/verify\.sh\" all --profile both --scope all' '$PRE_MERGE'"

test_summary
