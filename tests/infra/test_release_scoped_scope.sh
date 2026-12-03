#!/usr/bin/env bash
# Infrastructure test for task 4390.
# Validates that the release-sensitive crate list is correct and that
# verify.sh emits a correctly scoped release test pass.
#
# Assertions (drift-guard core, mirroring test_occt_gated_scope.sh Tests 1-3):
#   1. scripts/release-sensitive-crates.txt exists and is non-empty (after stripping comments/blanks).
#   2. Every declared entry is a real workspace member.
#   3. Declared set EQUALS the grep-derived release-sensitive set (drift catcher).
#      This is the load-bearing guard: it fails if a new release-sensitive test
#      lands in a crate not on the declared list.
#
# Plan-shape assertions (--print-plan oracle, added in step-3):
#   4. Gated release pass: cargo-test-occt-gated.sh with -p reify-eval --release
#      -- --test-threads=1; NO other OCCT crate; NO --workspace.
#   5. Ungated release pass: -p <crate> for each of the non-OCCT release-sensitive
#      crates; has --release; NO --workspace; NO --exclude; NO -p reify-eval.
#   6. Debug pass unchanged: gated debug still has all 4 OCCT crates; ungated debug
#      still uses --workspace --exclude.
#   7. Ordering: gated-release precedes ungated-release in the plan.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || { echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"; exit 1; }
source "$SCRIPT_DIR/test_helpers.sh"
[ -f "$SCRIPT_DIR/plan_capture_lib.sh" ] || { echo "ERROR: plan_capture_lib.sh not found at $SCRIPT_DIR/plan_capture_lib.sh"; exit 1; }
source "$SCRIPT_DIR/plan_capture_lib.sh"

# Source the shared release-scope library: release_declared_set + release_sensitive_set
# are the SINGLE implementations of the declared and grep-derived sets, shared with
# scripts/verify.sh so the two cannot drift apart (Test 3 below is the drift catcher
# that proves they agree).
[ -f "$REPO_ROOT/scripts/release-scope-lib.sh" ] || { echo "ERROR: release-scope-lib.sh not found at $REPO_ROOT/scripts/release-scope-lib.sh"; exit 1; }
source "$REPO_ROOT/scripts/release-scope-lib.sh"

# Source the OCCT-scope library to determine which release-sensitive crates are
# OCCT-touching (and therefore stay flock-gated in release).
[ -f "$REPO_ROOT/scripts/occt-scope-lib.sh" ] || { echo "ERROR: occt-scope-lib.sh not found at $REPO_ROOT/scripts/occt-scope-lib.sh"; exit 1; }
source "$REPO_ROOT/scripts/occt-scope-lib.sh"

CRATE_LIST="$REPO_ROOT/scripts/release-sensitive-crates.txt"

echo "=== Release-scoped scope tests ==="

# ---------------------------------------------------------------------------
# Test 1: declared list file exists and is non-empty
# ---------------------------------------------------------------------------
echo ""
echo "--- Test 1: scripts/release-sensitive-crates.txt exists and is non-empty ---"

assert "scripts/release-sensitive-crates.txt exists" \
    test -f "$CRATE_LIST"

assert "scripts/release-sensitive-crates.txt is non-empty after stripping comments/blanks" \
    bash -c "[ -f '$CRATE_LIST' ] && [ -n \"\$(grep -v '^\s*#' '$CRATE_LIST' | grep -v '^\s*\$')\" ]"

# ---------------------------------------------------------------------------
# Test 2: every declared entry is a real workspace member
# ---------------------------------------------------------------------------
echo ""
echo "--- Test 2: every declared crate is a real workspace member ---"

# Collect workspace members via cargo metadata.
WORKSPACE_MEMBERS="$(cargo metadata --format-version 1 --no-deps 2>/dev/null \
    | python3 -c "import sys,json; m=json.load(sys.stdin); [print(p['name']) for p in m['packages']]")"

# Declared set comes from the shared library (single source of truth).
DECLARED_CRATES="$(release_declared_set)"

while IFS= read -r crate; do
    [ -z "$crate" ] && continue
    assert "declared crate '$crate' is a real workspace member" \
        grep -qxF "$crate" <<< "$WORKSPACE_MEMBERS"
done <<< "$DECLARED_CRATES"

# ---------------------------------------------------------------------------
# Test 3: declared set equals grep-derived release-sensitive set
# ---------------------------------------------------------------------------
echo ""
echo "--- Test 3: declared set equals grep-derived release-sensitive set ---"

# Actual release-sensitive set comes from the shared library (single source of
# truth): an anchored grep over crates/ and gui/src-tauri/ for the
# release-sensitivity mechanisms.  The mechanisms, their patterns and the full
# rationale live in the release_sensitive_set doc comment in
# scripts/release-scope-lib.sh.
ACTUAL_SENSITIVE="$(release_sensitive_set)"

# Write both sets to temp files and diff for actionable failure output.
# On mismatch the diff is printed so the reader can see exactly which crate
# drifted without re-running locally.
_DECLARED_TMP="$(mktemp)"
_ACTUAL_TMP="$(mktemp)"
echo "$DECLARED_CRATES" | sort > "$_DECLARED_TMP"
echo "$ACTUAL_SENSITIVE" | sort > "$_ACTUAL_TMP"
_DIFF_OUT="$(diff "$_DECLARED_TMP" "$_ACTUAL_TMP" 2>&1 || true)"
rm -f "$_DECLARED_TMP" "$_ACTUAL_TMP"
if [ -n "$_DIFF_OUT" ]; then
    echo "  Release-sensitive set drift detected (< declared, > grep-derived):"
    echo "$_DIFF_OUT" | sed 's/^/    /'
fi
assert "declared release-sensitive set equals grep-derived set (no missing or extra entries)" \
    test -z "$_DIFF_OUT"

# ---------------------------------------------------------------------------
# Test 3b: the cfg_attr(debug_assertions, <token>) grammar shared by Mechanisms A
# (ignore) and D (should_panic) derives crates from a fixture tree
# ---------------------------------------------------------------------------
echo ""
echo "--- Test 3b: release_sensitive_set derives crates from cfg_attr(debug_assertions, ignore|should_panic) fixtures ---"
# Each fixture crate carries exactly ONE token, so a crate is derived only if that
# token's mechanism matches.  The spaced shapes pin that A and D accept the same
# whitespace; the multi-line shapes are rustfmt's output for a long attribute.
_FX_ROOT="$(mktemp -d)"
_fx_crate() {
    local crate="$1"; shift
    mkdir -p "$_FX_ROOT/crates/$crate/src"
    printf '%s\n' "$@" > "$_FX_ROOT/crates/$crate/src/lib.rs"
}
_fx_crate fx-mech-a-spaced '    #[cfg_attr( debug_assertions , ignore = "heavy")]'
_fx_crate fx-mech-d-spaced '    #[cfg_attr( debug_assertions , should_panic(expected = "boom"))]'
_fx_crate fx-mech-a-multiline \
    '#[cfg_attr(' '    debug_assertions,' '    ignore = "heavy"' ')]'
_fx_crate fx-mech-d-multiline \
    '#[cfg_attr(' '    debug_assertions,' '    should_panic(expected = "boom")' ')]'
_fx_crate fx-clean \
    '// #[cfg_attr(debug_assertions, should_panic)] in a comment only' \
    '// #[cfg_attr(' '//     debug_assertions,' '//     ignore = "heavy"' '// )]'
_FX_DERIVED="$(_RELEASE_SCOPE_LIB_REPO_ROOT="$_FX_ROOT" release_sensitive_set)"
rm -rf "$_FX_ROOT"
for _fx in fx-mech-a-spaced fx-mech-d-spaced fx-mech-a-multiline fx-mech-d-multiline; do
    assert "cfg_attr grammar: fixture crate '$_fx' is derived" \
        grep -qxF "$_fx" <<< "$_FX_DERIVED"
done
assert "cfg_attr grammar: fixture crate with the shapes only in comments is NOT derived" \
    bash -c "! grep -qxF 'fx-clean' <<< \"\$1\"" _ "$_FX_DERIVED"

# ---------------------------------------------------------------------------
# Test 3a: A5 release-scope EXIT guard — reify-mesh-morph has left the sensitive set
# ---------------------------------------------------------------------------
echo ""
echo "--- Test 3a: grep-derived set EXCLUDES reify-mesh-morph (A5 release-scope exit guard) ---"
# Task 5270 (PRD docs/prds/merge-gate-compile-cost.md §3 W3 / A5): reify-mesh-morph's
# sole release-sensitivity was two RUNTIME cfg!(debug_assertions) branches in
# crates/reify-mesh-morph/src/diagnostics.rs (the record_quality_remesh Pass/Unsupported
# "never touches a counter" tests). Those branches were removed by re-expressing the
# tests profile-invariantly, so the Mechanism C grep no longer matches this crate and it
# has exited scripts/release-sensitive-crates.txt.  This guard asserts the crate is ABSENT
# from the grep-derived set (the symmetric inverse of the old presence canary).
# Mechanism C itself stays live: reify-solver-elastic still exercises runtime
# cfg!(debug_assertions), so the detector is not dead code.
_MESH_MORPH_IN_DERIVED="$(printf '%s\n' "$ACTUAL_SENSITIVE" | grep -cxF 'reify-mesh-morph' || true)"
assert "grep-derived release_sensitive_set EXCLUDES reify-mesh-morph (A5 exit guard; Mechanism C removed for this crate)" \
    test "${_MESH_MORPH_IN_DERIVED:-0}" -eq 0

# ---------------------------------------------------------------------------
# Plan-shape assertions (Tests 4-7) — task 4451 folded contract
# Source of truth: scripts/verify.sh --print-plan (the oracle the orchestrator
# calls). --profile both --scope all forces the full plan. The RAW dump is
# captured and certified complete by plan_capture_lib.sh's capture_print_plan,
# then reduced to its command lines with plan_strip_comments (env lines dropped).
#
# Folded contract (task 4451):
#   - NO cargo-test-occt-gated.sh invocation in the plan
#   - Release nextest pass: one `cargo nextest run -p <all-release-sensitive> --release`
#     (reify-eval is now folded into the nextest release pass alongside non-OCCT crates)
#   - Debug pass: `cargo nextest run --workspace` with NO --exclude (OCCT folded in)
# ---------------------------------------------------------------------------
TEST_PLAN_FULL=""
capture_print_plan TEST_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    bash "$REPO_ROOT/scripts/verify.sh" test --profile both --scope all --print-plan || true
assert "test plan capture is complete" plan_capture_complete "$TEST_PLAN_FULL"
TEST_PLAN_SEGS="$(plan_strip_comments "$TEST_PLAN_FULL")"

# All release-sensitive crates (declared set from the shared lib).
_OCCT_DECLARED_STR="$(occt_declared_set)"

# Extract the nextest release pass (no gated wrapper).
NEXTEST_RELEASE="$(printf '%s\n' "$TEST_PLAN_SEGS" \
    | grep -v 'cargo-test-occt-gated\.sh' \
    | grep -E 'cargo nextest run' \
    | grep -- '--release' || true)"
export NEXTEST_RELEASE

echo ""
echo "--- Test 4: no gated release pass; nextest release pass exists with -p reify-eval (task 4451) ---"
# Task 4451: reify-eval (OCCT ∩ release-sensitive) is folded into the nextest
# release pass. No flock wrapper is used; the nextest occt group bounds concurrency.
assert "plan has NO cargo-test-occt-gated.sh invocation at all (task 4451: fold)" \
    bash -c "! printf '%s\n' \"\$TEST_PLAN_SEGS\" | grep -q 'cargo-test-occt-gated\.sh'"
assert "nextest release pass exists (cargo nextest run ... --release, no gated wrapper)" \
    test -n "$NEXTEST_RELEASE"
assert "nextest release pass has '-p reify-eval' (OCCT∩release-sensitive, folded, task 4451)" \
    bash -c "printf '%s' \"\$NEXTEST_RELEASE\" | grep -qF ' -p reify-eval'"
assert "nextest release pass does NOT have '--workspace' (sensitivity-scoped)" \
    bash -c "! printf '%s' \"\$NEXTEST_RELEASE\" | grep -qF ' --workspace'"
assert "nextest release pass does NOT have '-- --test-threads=1' (nextest serializes via occt group)" \
    bash -c "! printf '%s' \"\$NEXTEST_RELEASE\" | grep -qF '-- --test-threads=1'"

echo ""
echo "--- Test 5: nextest release pass has '-p <crate>' for each release-sensitive crate (task 4451) ---"
# After the fold, ALL release-sensitive crates (incl. reify-eval) go through the
# single nextest release pass. The OCCT/non-OCCT split is gone.
while IFS= read -r _c; do
    [ -z "$_c" ] && continue
    assert "nextest release has '-p $_c' (release-sensitive, task 4451)" \
        bash -c "printf '%s' \"\$NEXTEST_RELEASE\" | grep -qF ' -p $_c'"
done <<< "$DECLARED_CRATES"
assert "nextest release has '--release'" \
    bash -c "printf '%s' \"\$NEXTEST_RELEASE\" | grep -qF ' --release'"
assert "nextest release does NOT contain --workspace" \
    bash -c "! printf '%s' \"\$NEXTEST_RELEASE\" | grep -qF ' --workspace'"
assert "nextest release does NOT contain --exclude" \
    bash -c "! printf '%s' \"\$NEXTEST_RELEASE\" | grep -qF ' --exclude'"

echo ""
echo "--- Test 6: debug pass is 'cargo nextest run --workspace' with NO --exclude (OCCT folded in, task 4451) ---"
NEXTEST_DEBUG="$(printf '%s\n' "$TEST_PLAN_SEGS" \
    | grep -E 'cargo nextest run --workspace' \
    | grep -v -- '--release' || true)"
export NEXTEST_DEBUG

assert "debug nextest pass exists (cargo nextest run --workspace, no --release)" \
    test -n "$NEXTEST_DEBUG"
assert "debug nextest pass has --workspace (full-workspace)" \
    bash -c "printf '%s' \"\$NEXTEST_DEBUG\" | grep -qF ' --workspace'"
assert "debug nextest pass has NO --exclude (OCCT folded in, task 4451)" \
    bash -c "! printf '%s' \"\$NEXTEST_DEBUG\" | grep -qF ' --exclude'"
assert "debug nextest pass does NOT have --release" \
    bash -c "! printf '%s' \"\$NEXTEST_DEBUG\" | grep -qF ' --release'"

echo ""
echo "--- Test 7: debug pass appears before release pass in the plan (task 4451) ---"
# Ordering: debug nextest pass (--workspace) before release nextest pass (-p ... --release).
_DEBUG_IDX="$(printf '%s\n' "$TEST_PLAN_SEGS" \
    | grep -nE 'cargo nextest run --workspace' | grep -v -- '--release' | head -1 | cut -d: -f1 || true)"
_RELEASE_IDX="$(printf '%s\n' "$TEST_PLAN_SEGS" \
    | grep -v 'cargo-test-occt-gated' \
    | grep -nE 'cargo nextest run' \
    | grep -- '--release' | head -1 | cut -d: -f1 || true)"
assert "debug nextest pass (segment ${_DEBUG_IDX:-?}) precedes release nextest pass (segment ${_RELEASE_IDX:-?})" \
    bash -c "[ '${_DEBUG_IDX:-0}' -gt 0 ] && [ '${_RELEASE_IDX:-0}' -gt 0 ] && [ '${_DEBUG_IDX:-0}' -lt '${_RELEASE_IDX:-0}' ]"

test_summary
