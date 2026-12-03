#!/usr/bin/env bash
# Infrastructure test for task 5289.
# Validates REIFY_GUI_RETRY_SPECS failed-spec forwarding in verify.sh's gui block.
#
# PRD docs/prds/verify-retry-failed-only.md leaf γ (§4.2): on a merge-gate
# narrowed retry, the gui block runs ONLY the named failed vitest specs via
# `npm test -- <specs>` (== `vitest run <specs>`, since npm test == vitest run),
# driven by the REIFY_GUI_RETRY_SPECS env var that dark-factory sets in
# verify_env. The specs are gui-root-relative vitest paths (e.g.
# `src/__tests__/foo.test.ts`) — the block cd's into gui/ (wrap_subshell gui),
# so gui-relative positionals match. When REIFY_GUI_RETRY_SPECS is unset OR
# empty, the block runs the full suite (`npm test`) byte-identically to today —
# the §4.3 loud full-fallback for an empty gui subset (empty subset => run the
# full suite), which also guarantees zero plan drift for every existing
# non-retry invocation. As defense-in-depth, a non-empty value carrying any
# character outside the [A-Za-z0-9._/ -] allowlist (shell metacharacters — the
# specs are interpolated raw into a `bash -c '…'` string) is likewise rejected
# and falls back to the full suite with a stderr warning (Test 6). A value
# where every character is individually allowlisted but some space-delimited
# token still begins with '-' (e.g. `--run`) is also rejected, since that
# would forward cleanly to `npm test -- --run` and be parsed by vitest as an
# option rather than a spec path (Test 7).
#
# Oracle: verify.sh --print-plan (hermetic — never runs cargo/npm; the gui
# block has no PRINT_PLAN special-casing, so it reads REIFY_GUI_RETRY_SPECS
# identically in print and execute modes, and the emitted plan line directly
# encodes the forwarding mechanism). Each plan is captured with
# plan_capture_lib.sh's capture_print_plan and certified complete, as in
# test_verify_failfast_order.sh's top-of-file captures.
#
# OUT OF SCOPE (owned by sibling leaves; not asserted here): the honest
# @@REIFY_RETRY_SCOPE=failed_only@@ marker + subset counts (leaf δ, §8), the
# tree-OID sidecar guard + loud full-fallback (leaf α), and the
# nextest/run_all member subsets (α/β). This leaf touches only the gui line.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || { echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"; exit 1; }
source "$SCRIPT_DIR/test_helpers.sh"
[ -f "$SCRIPT_DIR/plan_capture_lib.sh" ] || { echo "ERROR: plan_capture_lib.sh not found at $SCRIPT_DIR/plan_capture_lib.sh"; exit 1; }
source "$SCRIPT_DIR/plan_capture_lib.sh"

echo "=== verify.sh gui REIFY_GUI_RETRY_SPECS forwarding tests (task 5289) ==="

# Capture four plans that differ ONLY in the REIFY_GUI_RETRY_SPECS environment.
# Each RAW dump is captured and certified complete by plan_capture_lib.sh's
# capture_print_plan, then reduced to its command lines with
# plan_strip_comments. --print-plan is hermetic (no cargo/npm executed).
RETRY_PLAN_FULL=""
MULTI_PLAN_FULL=""
EMPTY_PLAN_FULL=""
PLAIN_PLAN_FULL=""
capture_print_plan RETRY_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    env REIFY_GUI_RETRY_SPECS='src/__tests__/foo.test.ts' bash "$REPO_ROOT/scripts/verify.sh" test --scope all --print-plan || true
capture_print_plan MULTI_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    env REIFY_GUI_RETRY_SPECS='src/__tests__/foo.test.ts src/__tests__/bar.test.ts' bash "$REPO_ROOT/scripts/verify.sh" test --scope all --print-plan || true
capture_print_plan EMPTY_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    env REIFY_GUI_RETRY_SPECS='' bash "$REPO_ROOT/scripts/verify.sh" test --scope all --print-plan || true
capture_print_plan PLAIN_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    bash "$REPO_ROOT/scripts/verify.sh" test --scope all --print-plan || true
RETRY_PLAN="$(plan_strip_comments "$RETRY_PLAN_FULL")"
MULTI_PLAN="$(plan_strip_comments "$MULTI_PLAN_FULL")"
EMPTY_PLAN="$(plan_strip_comments "$EMPTY_PLAN_FULL")"
PLAIN_PLAN="$(plan_strip_comments "$PLAIN_PLAN_FULL")"
export RETRY_PLAN MULTI_PLAN EMPTY_PLAN PLAIN_PLAN

# ===========================================================================
# Test 0: the captures are COMPLETE, before any check consumes them
# ===========================================================================
echo ""
echo "--- Test 0: the verify.sh plan captures are complete ---"

assert "retry plan (single spec): capture is complete" plan_capture_complete "$RETRY_PLAN_FULL"
assert "multi plan (two specs): capture is complete" plan_capture_complete "$MULTI_PLAN_FULL"
assert "empty plan (REIFY_GUI_RETRY_SPECS=''): capture is complete" plan_capture_complete "$EMPTY_PLAN_FULL"
assert "plain plan (no spec override): capture is complete" plan_capture_complete "$PLAIN_PLAN_FULL"

# ===========================================================================
# Test 1: single failed spec forwarded via `npm test -- <spec>`  [primary RED]
# ===========================================================================
echo ""
echo "--- Test 1: single failed spec forwarded (npm test -- <spec>) ---"

# RED before step-2: today the gui block emits plain `npm test`, so the full
# forwarded chain is absent.
assert "retry plan: gui chain forwards the failed spec (npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh src/__tests__/foo.test.ts)" \
    bash -c 'printf "%s\n" "$1" | grep -qF "npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh src/__tests__/foo.test.ts"' _ "$RETRY_PLAN"

# ===========================================================================
# Test 2: multiple failed specs forwarded, order preserved  [RED]
# ===========================================================================
echo ""
echo "--- Test 2: multiple failed specs forwarded in order ---"

assert "multi plan: both failed specs forwarded in order (runner foo bar)" \
    bash -c 'printf "%s\n" "$1" | grep -qF "../scripts/gui-vitest-run.sh src/__tests__/foo.test.ts src/__tests__/bar.test.ts"' _ "$MULTI_PLAN"

# ===========================================================================
# Test 3: preservation — plain plan (no env) keeps the full suite, no subset
# (green before AND after; the non-retry path must stay byte-identical)
# ===========================================================================
echo ""
echo "--- Test 3: plain plan (no env) keeps full npm test, no spec forwarding ---"

assert "plain plan: gui chain intact (npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh)" \
    bash -c 'printf "%s\n" "$1" | grep -qF "npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh"' _ "$PLAIN_PLAN"

assert "plain plan: no failed-spec forwarding (no spec forwarded to the runner)" \
    bash -c '! printf "%s\n" "$1" | grep -qF "gui-vitest-run.sh "' _ "$PLAIN_PLAN"

# ===========================================================================
# Test 4: §4.3 fallback — empty REIFY_GUI_RETRY_SPECS behaves like plain
# (empty subset => full-run fallback; also green before AND after)
# ===========================================================================
echo ""
echo "--- Test 4: empty REIFY_GUI_RETRY_SPECS => full suite (like plain) ---"

assert "empty-env plan: gui chain intact (npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh)" \
    bash -c 'printf "%s\n" "$1" | grep -qF "npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh"' _ "$EMPTY_PLAN"

assert "empty-env plan: no failed-spec forwarding (empty subset => full-run fallback, §4.3)" \
    bash -c '! printf "%s\n" "$1" | grep -qF "gui-vitest-run.sh "' _ "$EMPTY_PLAN"

# ===========================================================================
# Test 5: isolation — retry touches ONLY the gui line; other suites intact
# (green before AND after; guards against γ leaking into non-gui suites)
# ===========================================================================
echo ""
echo "--- Test 5: retry touches only the gui line (nextest suite intact) ---"

assert "retry plan: cargo nextest run --workspace still present (γ touches only gui)" \
    bash -c 'printf "%s\n" "$1" | grep -qF "cargo nextest run --workspace"' _ "$RETRY_PLAN"

# ===========================================================================
# Test 6: robustness — a REIFY_GUI_RETRY_SPECS value carrying shell
# metacharacters is rejected by the allowlist and falls back to the full
# `npm test` (defense-in-depth: the raw value is interpolated into a
# `bash -c '…'` string, so an unfiltered `;`, `$(…)`, glob, etc. would be
# evaluated at exec time). The rejected payload must never reach the plan.
# See the SHELL-SAFETY note in scripts/verify.sh's gui block.
# ===========================================================================
echo ""
echo "--- Test 6: hostile spec value rejected => full suite, nothing forwarded ---"

# stderr carries the expected 'WARNING — …' loud-fallback line; drop it (2>/dev/null)
# so the capture holds only the (stdout) plan. --print-plan never executes the
# plan, and the allowlist rejects the value before it is forwarded, so the
# payloads below are inert literals — single-quoted into one env argv word,
# which env never evaluates, so nothing runs them.
INJECT_PLAN_FULL=""
SUBST_PLAN_FULL=""
capture_print_plan INJECT_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    env REIFY_GUI_RETRY_SPECS='src/__tests__/foo.test.ts; echo INJECTED' bash "$REPO_ROOT/scripts/verify.sh" test --scope all --print-plan 2>/dev/null || true
capture_print_plan SUBST_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    env REIFY_GUI_RETRY_SPECS='$(echo INJECTED)' bash "$REPO_ROOT/scripts/verify.sh" test --scope all --print-plan 2>/dev/null || true
assert "inject plan (';'): capture is complete" plan_capture_complete "$INJECT_PLAN_FULL"
assert "subst plan ('\$(…)'): capture is complete" plan_capture_complete "$SUBST_PLAN_FULL"
INJECT_PLAN="$(plan_strip_comments "$INJECT_PLAN_FULL")"
SUBST_PLAN="$(plan_strip_comments "$SUBST_PLAN_FULL")"
export INJECT_PLAN SUBST_PLAN

assert "inject plan (';'): value not forwarded (no spec forwarded to the runner)" \
    bash -c '! printf "%s\n" "$1" | grep -qF "gui-vitest-run.sh "' _ "$INJECT_PLAN"

assert "inject plan (';'): falls back to full suite (npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh)" \
    bash -c 'printf "%s\n" "$1" | grep -qF "npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh"' _ "$INJECT_PLAN"

assert "inject plan (';'): payload never reaches the plan (no 'INJECTED')" \
    bash -c '! printf "%s\n" "$1" | grep -qF "INJECTED"' _ "$INJECT_PLAN"

assert "subst plan ('\$(…)'): value not forwarded (no spec forwarded to the runner)" \
    bash -c '! printf "%s\n" "$1" | grep -qF "gui-vitest-run.sh "' _ "$SUBST_PLAN"

assert "subst plan ('\$(…)'): payload never reaches the plan (no 'INJECTED')" \
    bash -c '! printf "%s\n" "$1" | grep -qF "INJECTED"' _ "$SUBST_PLAN"

# ===========================================================================
# Test 7: robustness — a token beginning with '-' is rejected even though
# every character is individually allowlisted (e.g. `--run`, `-x`): forwarded
# raw, it would land as `npm test -- --run`, which vitest parses as an option
# rather than a spec path. Same §4.3 loud full-fallback as Test 6. A mixed
# value (one real spec + one flag-like token) must be rejected wholesale, not
# silently filtered down to the real spec.
# ===========================================================================
echo ""
echo "--- Test 7: token beginning with '-' rejected => full suite, nothing forwarded ---"

FLAG_PLAN_FULL=""
MIXED_FLAG_PLAN_FULL=""
capture_print_plan FLAG_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    env REIFY_GUI_RETRY_SPECS='--run' bash "$REPO_ROOT/scripts/verify.sh" test --scope all --print-plan 2>/dev/null || true
capture_print_plan MIXED_FLAG_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    env REIFY_GUI_RETRY_SPECS='src/__tests__/foo.test.ts --coverage' bash "$REPO_ROOT/scripts/verify.sh" test --scope all --print-plan 2>/dev/null || true
assert "flag plan ('--run'): capture is complete" plan_capture_complete "$FLAG_PLAN_FULL"
assert "mixed flag plan (spec + '--coverage'): capture is complete" plan_capture_complete "$MIXED_FLAG_PLAN_FULL"
FLAG_PLAN="$(plan_strip_comments "$FLAG_PLAN_FULL")"
MIXED_FLAG_PLAN="$(plan_strip_comments "$MIXED_FLAG_PLAN_FULL")"
export FLAG_PLAN MIXED_FLAG_PLAN

assert "flag plan ('--run'): value not forwarded (no spec forwarded to the runner)" \
    bash -c '! printf "%s\n" "$1" | grep -qF "gui-vitest-run.sh "' _ "$FLAG_PLAN"

assert "flag plan ('--run'): falls back to full suite (npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh)" \
    bash -c 'printf "%s\n" "$1" | grep -qF "npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh"' _ "$FLAG_PLAN"

assert "mixed flag plan (spec + '--coverage'): rejected wholesale, not forwarded (no spec forwarded to the runner)" \
    bash -c '! printf "%s\n" "$1" | grep -qF "gui-vitest-run.sh "' _ "$MIXED_FLAG_PLAN"

assert "mixed flag plan (spec + '--coverage'): falls back to full suite" \
    bash -c 'printf "%s\n" "$1" | grep -qF "npm ci && npm run typecheck && ../scripts/gui-vitest-run.sh"' _ "$MIXED_FLAG_PLAN"

test_summary
