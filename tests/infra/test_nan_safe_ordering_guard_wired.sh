#!/usr/bin/env bash
# Infrastructure test for task 5093 (INV-FEA-3 regression guard).
# Validates that scripts/verify.sh's lint plan includes a guarded, timeout-
# wrapped invocation of scripts/check-nan-safe-ordering.sh, that the script
# exists/executes and passes clean on the current tree, and — the task's
# user-observable signal — that the gate actually DETECTS a synthetic unguarded
# `partial_cmp(...).unwrap_or(Ordering::Equal)` and CLEARS it once annotated
# with the `// nan-safe:allow` escape. Mirrors test_event_inventory_wired.sh.
# Gate wiring only: the lexer matrix lives in
# tests/infra/test_rust_production_view_lib.py.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || { echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"; exit 1; }
source "$SCRIPT_DIR/test_helpers.sh"
[ -f "$SCRIPT_DIR/plan_capture_lib.sh" ] || { echo "ERROR: plan_capture_lib.sh not found at $SCRIPT_DIR/plan_capture_lib.sh"; exit 1; }
source "$SCRIPT_DIR/plan_capture_lib.sh"

echo "=== check-nan-safe-ordering.sh wiring tests ==="

# The orchestrator runs scripts/verify.sh, so wiring is asserted against its
# --scope all plans (--include-infra for the lint-side infra leaf). Each RAW dump
# is captured and certified complete by plan_capture_lib.sh's capture_print_plan,
# then reduced to its command lines; certification needs the comment markers.
LINT_PLAN_FULL=""
TEST_PLAN_FULL=""
capture_print_plan LINT_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    bash "$REPO_ROOT/scripts/verify.sh" lint --scope all --include-infra --print-plan || true
capture_print_plan TEST_PLAN_FULL "${REIFY_PLAN_CAPTURE_RETRIES:-3}" \
    bash "$REPO_ROOT/scripts/verify.sh" test --profile both --scope all --include-infra --print-plan || true
LINT_PLAN_SEGS="$(plan_strip_comments "$LINT_PLAN_FULL")"
TEST_PLAN_SEGS="$(plan_strip_comments "$TEST_PLAN_FULL")"

# -- (a0): the captures are COMPLETE, before any check consumes them -----------
echo ""
echo "--- (a0): the verify.sh plan captures are complete ---"
assert "a0: lint plan capture is complete (structural markers present)" \
    plan_capture_complete "$LINT_PLAN_FULL"
assert "a0: test plan capture is complete (structural markers present)" \
    plan_capture_complete "$TEST_PLAN_FULL"
# Positive controls: a complete-but-empty plan would satisfy (f)'s negation.
assert "a0: lint plan carries at least one command line" \
    test "$(plan_count_noncomment_lines "$LINT_PLAN_FULL")" -gt 0
assert "a0: test plan carries a 'cargo (test|nextest run)' step" \
    plan_match "$TEST_PLAN_SEGS" 'cargo (test|nextest run)'

# -- (a): script is referenced in the lint plan --------------------------------
echo ""
echo "--- (a): scripts/check-nan-safe-ordering.sh is in the lint plan ---"
assert "lint plan contains 'scripts/check-nan-safe-ordering.sh'" \
    plan_match "$LINT_PLAN_SEGS" 'scripts/check-nan-safe-ordering.sh'

# -- (b): if-test-f guard is used ---------------------------------------------
echo ""
echo "--- (b): if test -f guard is used in the lint plan ---"
assert "lint plan contains 'if test -f scripts/check-nan-safe-ordering.sh'" \
    plan_match "$LINT_PLAN_SEGS" 'if test -f scripts/check-nan-safe-ordering.sh'

# -- (c): WARNING echo is present for guard-skip branch -----------------------
echo ""
echo "--- (c): WARNING echo for guard-skip branch in the lint plan ---"
assert "lint plan has WARNING echo for check-nan-safe-ordering.sh skip" \
    plan_match "$LINT_PLAN_SEGS" 'WARNING.*check-nan-safe-ordering'

# -- (d): invocation is wrapped with timeout --kill-after=60 ------------------
echo ""
echo "--- (d): timeout --kill-after=60 wraps the invocation in the lint plan ---"
# Exact-shape pattern: it cannot span &&-separated clauses because every segment
# between 'timeout --kill-after=60' and the script name is a short anchored class
# with no greedy '.*'.
TIMEOUT_PATTERN='timeout --kill-after=60 [0-9]+m bash scripts/check-nan-safe-ordering\.sh'
assert "lint plan wraps check-nan-safe-ordering.sh with 'timeout --kill-after=60'" \
    plan_match "$LINT_PLAN_SEGS" "$TIMEOUT_PATTERN"

# Synthetic-negative: the tight pattern must reject a 'timeout' on a different
# clause than the script (a greedy '.*' regex would silently pass this).
assert "TIMEOUT_PATTERN rejects: timeout on a different clause than the script" \
    bash -c "! echo 'lint_command: timeout --kill-after=60 30m cargo clippy && bash scripts/check-nan-safe-ordering.sh' | grep -qE '$TIMEOUT_PATTERN'"

# -- (e): script exists and is executable on disk ------------------------------
echo ""
echo "--- (e): scripts/check-nan-safe-ordering.sh exists and is executable ---"
assert "scripts/check-nan-safe-ordering.sh exists" \
    test -f "$REPO_ROOT/scripts/check-nan-safe-ordering.sh"
assert "scripts/check-nan-safe-ordering.sh is executable" \
    test -x "$REPO_ROOT/scripts/check-nan-safe-ordering.sh"

# -- (f): script is NOT in the test plan (placement in lint only) --------------
echo ""
echo "--- (f): scripts/check-nan-safe-ordering.sh is NOT in the test plan ---"
# Negated in THIS shell: a `bash -c` child lacking plan_match would read
# command-not-found as a pass.
_plan_lacks() { ! plan_match "$1" "$2"; }
assert "test plan does NOT reference scripts/check-nan-safe-ordering.sh" \
    _plan_lacks "$TEST_PLAN_SEGS" 'scripts/check-nan-safe-ordering[.]sh'

# -- (g): script runs clean (exit 0) against the current tree ------------------
echo ""
echo "--- (g): check-nan-safe-ordering.sh exits 0 on the current tree ---"
assert "bash scripts/check-nan-safe-ordering.sh --repo-root REPO_ROOT exits 0" \
    bash "$REPO_ROOT/scripts/check-nan-safe-ordering.sh" --repo-root "$REPO_ROOT"
assert "bash scripts/check-nan-safe-ordering.sh exits 0 with CWD=repo root (mirrors lint_command)" \
    bash -c "cd '$REPO_ROOT' && bash scripts/check-nan-safe-ordering.sh"

# -- (h): DETECTION — the task's user-observable signal ------------------------
# Prove detection (not just presence-of-string-in-script) against a throwaway
# git repo: a synthetic unguarded site in a covered crate is FLAGGED; the same
# site CLEARS once annotated with `// nan-safe:allow`; a doc-comment mention is
# NOT flagged.
echo ""
echo "--- (h): gate detects a synthetic unguarded pattern and honors the escape ---"
GATE="$REPO_ROOT/scripts/check-nan-safe-ordering.sh"
DET_TMP="$(mktemp -d)"
cleanup_det() { rm -rf "$DET_TMP"; }
trap cleanup_det EXIT

# _exits_with <want> <cmd...> — assert an EXACT exit code, not merely non-zero.
# The gate's contract distinguishes exit 1 (violation found) from exit 2
# (usage / not-a-work-tree error); a bare `! cmd` would conflate them, so a
# gate that crashed with a usage error on every invocation would satisfy every
# detection assertion below. Ported from
# task/5076:tests/infra/test_compute_trampoline_registration_wired.sh.
_exits_with() {
    local want="$1"; shift
    local rc=0
    "$@" || rc=$?
    [ "$rc" -eq "$want" ] && return 0
    echo "expected exit $want, got $rc from: $*"
    return 1
}

# Reusable single-file fixture harness, mirroring task/5076's FIX /
# write_baseline / stage idiom. This gate has ONE pass and needs only one
# covered-crate file, so write_fixture/stage are sized down to that.
FIX="$DET_TMP/fixture"
mkdir -p "$FIX"
git -C "$FIX" init -q
git -C "$FIX" config user.email test@invalid.local
git -C "$FIX" config user.name test

# write_fixture — reads the heredoc from stdin into the one covered-crate file
# (crates/reify-fdm is in SCOPE_PATHSPECS).
write_fixture() {
    mkdir -p "$FIX/crates/reify-fdm/src"
    cat > "$FIX/crates/reify-fdm/src/lib.rs"
}

# The gate's source set is `git ls-files`-hermetic: every fixture mutation
# MUST be re-staged via stage() or it is invisible to the gate. This is the #1
# way these fixtures silently pass vacuously.
stage() { git -C "$FIX" add -A; }

# unguarded → flagged (gate exits 1)
write_fixture <<'RS'
fn s(v: &mut Vec<f64>) { v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)); }
RS
stage
assert "gate FLAGS a synthetic unguarded partial_cmp().unwrap_or(Ordering::Equal) in a covered crate" \
    _exits_with 1 bash "$GATE" --repo-root "$FIX"

# annotated → cleared (gate exits 0)
write_fixture <<'RS'
fn s(v: &mut Vec<f64>) { v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)); } // nan-safe:allow — guarded upstream
RS
stage
assert "gate CLEARS the same site once annotated with // nan-safe:allow" \
    _exits_with 0 bash "$GATE" --repo-root "$FIX"

# doc-comment mention → not flagged
write_fixture <<'RS'
/// avoid partial_cmp(...).unwrap_or(Ordering::Equal) here; use total_cmp
fn s() {}
RS
stage
assert "gate does NOT flag a doc-comment mention of the hazard" \
    _exits_with 0 bash "$GATE" --repo-root "$FIX"

# ===========================================================================
# hD — production-view wiring smoke. One fixture shows that the hazard rule
# reads the shared lib's LEXED depth and its test-module skipper: a raw-brace
# view would hide the production hazard (line 12), and a view with no skipper
# would flag the in-module one (line 7). The lexer shapes themselves are
# pinned in tests/infra/test_rust_production_view_lib.py.
# ===========================================================================
echo ""
echo "--- (hD): the hazard rule reads the shared production view ---"

# _gate_keeping_stderr <stderr-file> [prefix...] — one gate run over $FIX,
# optionally under a prefix such as `env PATH=…`, its stderr kept in the file.
_gate_keeping_stderr() {
    local err="$1"; shift
    "$@" bash "$GATE" --repo-root "$FIX" >/dev/null 2>"$err"
}

write_fixture <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    fn renders_an_open_brace() {
        assert_eq!(render(), "{ open brace in a string");
        let mut v = Vec::<f64>::new();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    }
}

pub fn sort_all(v: &mut Vec<f64>) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
}
RS
stage
HD_ERR="$DET_TMP/hD.stderr"
assert "hD: the gate flags the fixture (exit 1)" \
    _exits_with 1 _gate_keeping_stderr "$HD_ERR"
assert "hD: ...at the production hazard below the test module (lib.rs:12)" \
    grep -qF 'src/lib.rs:12:' "$HD_ERR"
assert "hD: ...and not at the hazard inside the cfg(test) module (lib.rs:7)" \
    bash -c "! grep -qF 'src/lib.rs:7:' '$HD_ERR'"

# hD (mawk) — the same fixture with `awk` PATH-shadowed to mawk covers the
# gate's own appended rule, which the lib test's mawk cases cannot see. The
# skip sits OUTSIDE the assert: assert counts any zero-exit checker as a PASS.
if command -v mawk >/dev/null 2>&1; then
    MAWK_SHIM="$DET_TMP/mawk-shim"
    mkdir -p "$MAWK_SHIM"
    ln -s "$(command -v mawk)" "$MAWK_SHIM/awk"
    HD_MAWK_ERR="$DET_TMP/hD-mawk.stderr"
    assert "hD (mawk): under PATH-shadowed mawk the gate still flags the fixture (exit 1)" \
        _exits_with 1 _gate_keeping_stderr "$HD_MAWK_ERR" env PATH="$MAWK_SHIM:$PATH"
    assert "hD (mawk): ...at the production line (lib.rs:12)" \
        grep -qF 'src/lib.rs:12:' "$HD_MAWK_ERR"
    assert "hD (mawk): ...and not at the in-module line (lib.rs:7)" \
        bash -c "! grep -qF 'src/lib.rs:7:' '$HD_MAWK_ERR'"
else
    echo "  SKIP: hD (mawk portability) — mawk is not on PATH on this host."
fi

# ===========================================================================
# hF — an awk failure mid-scan is the documented exit 2 with a diagnostic,
# never awk's own status: an awk that always exits 1 must not read as
# "violation found".
# ===========================================================================
echo ""
echo "--- (hF): an awk failure mid-scan is exit 2, not silently conflated with exit 1 ---"
write_fixture <<'RS'
pub fn nothing() {}
RS
stage
AWK_FAIL_SHIM="$DET_TMP/awk-fail-shim"
mkdir -p "$AWK_FAIL_SHIM"
printf '#!/bin/sh\nexit 1\n' > "$AWK_FAIL_SHIM/awk"
chmod +x "$AWK_FAIL_SHIM/awk"
HF_ERR="$DET_TMP/hF.stderr"
assert "hF1: an awk failure while scanning a CLEAN fixture is surfaced as exit 2, not exit 1" \
    _exits_with 2 _gate_keeping_stderr "$HF_ERR" env PATH="$AWK_FAIL_SHIM:$PATH"
assert "hF1: the awk-failure path prints a diagnostic naming the file being scanned" \
    grep -q 'ERROR: awk failed while scanning' "$HF_ERR"

# ===========================================================================
# hG — the gate passes no quiet_eof, so the lib's EOF lexer-balance WARN
# reaches its stderr (verdict-neutral: the exit code is unaffected), and the
# live tree is balanced, so the WARN does not fire there.
# ===========================================================================
echo ""
echo "--- (hG): lexer state left unbalanced at EOF is a loud WARN, not a silent pass ---"

write_fixture <<'RS'
pub fn nothing() {
RS
stage
HG_ERR="$DET_TMP/hG.stderr"
assert "hG1: an unbalanced brace at EOF stays exit 0 (verdict-neutral — no hazard in this fixture)" \
    _exits_with 0 _gate_keeping_stderr "$HG_ERR"
assert "hG1: ...and prints a WARN naming the unbalanced state to stderr" \
    grep -q 'WARN:.*lexer state unbalanced at EOF' "$HG_ERR"

assert "hG2: the WARN does not fire on the live, balanced tree" \
    bash -c "! bash '$GATE' --repo-root '$REPO_ROOT' 2>&1 1>/dev/null | grep -q 'WARN:.*lexer state unbalanced'"

# ===========================================================================
# hH — the `nan-safe:allow` escape is matched against the dropped `//` comment
# text (comment_tail), not raw $0: a token inside a string on the hazard's
# line must not suppress it.
# ===========================================================================
echo ""
echo "--- (hH): the nan-safe:allow escape only counts from a real comment ---"

write_fixture <<'RS'
pub fn sort_all(v: &mut Vec<f64>) { let _m = "nan-safe:allow"; v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)); }
RS
stage
assert "hH1: a 'nan-safe:allow' token inside a STRING literal does not suppress a real hazard on the same line" \
    _exits_with 1 bash "$GATE" --repo-root "$FIX"

write_fixture <<'RS'
fn s(v: &mut Vec<f64>) { v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)); } // nan-safe:allow — guarded upstream
RS
stage
assert "hH2: CONTROL — a real trailing '// nan-safe:allow' comment still clears the site" \
    _exits_with 0 bash "$GATE" --repo-root "$FIX"

# ===========================================================================
# hI — an EMPTY scan set (no tracked .rs file matches any SCOPE_PATHSPECS —
# a crate rename, a module move, a repo reorg) must fail loudly, not exit 0
# vacuously: from the caller's side, "scanned nothing" and "scanned
# everything and found it clean" look identical unless the gate says so.
# Pre-existing (not introduced by this task's port), but this amendment
# pass is specifically a hardening sweep on this gate's failure modes.
#
# Uses its OWN throwaway repo, not the write_fixture/FIX harness above:
# write_fixture always targets crates/reify-fdm (a COVERED path), so an
# empty scan set needs a repo with no covered crate at all.
# ===========================================================================
echo ""
echo "--- (hI): an empty scan set is a loud error, not a silent vacuous pass ---"
EMPTY_FIX="$DET_TMP/empty-fixture"
mkdir -p "$EMPTY_FIX/crates/reify-unrelated-crate/src"
git -C "$EMPTY_FIX" init -q
git -C "$EMPTY_FIX" config user.email test@invalid.local
git -C "$EMPTY_FIX" config user.name test
cat > "$EMPTY_FIX/crates/reify-unrelated-crate/src/lib.rs" <<'RS'
pub fn nothing() {}
RS
git -C "$EMPTY_FIX" add -A
assert "hI1: a repo with no tracked .rs file matching SCOPE_PATHSPECS exits 2, not a silent 0" \
    _exits_with 2 bash "$GATE" --repo-root "$EMPTY_FIX"
assert "hI1: ...and prints a diagnostic naming the stale scope" \
    bash -c "bash '$GATE' --repo-root '$EMPTY_FIX' 2>&1 | grep -q 'ERROR: no tracked .rs files matched SCOPE_PATHSPECS'"

# ===========================================================================
# hJ — CHARACTERIZATION pin of an ACCEPTED OVER-FLAG (task 5159).
#
# WHAT IS PINNED: the gate flags the fragment `unwrap_or( … Ordering::Equal
# … )` even when the `Option<Ordering>` being defaulted comes from
# `Iterator::find` on an ALREADY-`total_cmp`-based comparator, where no NaN
# hazard exists. Flagged (hJ1); cleared by the escape (hJ2).
#
# PINNED AS ACCEPTED, NOT AS A DEFECT TO BE TIDIED UP. Why the matcher stays
# fragment-based, and why narrowing it is rejected, is recorded ONCE,
# canonically, in docs/prds/compute-fea-hardening.md "Resolved design
# decision 9" §G — read that before proposing a narrower regex. It is not
# restated here on purpose: three copies of one argument is the drift
# decision 9 exists to stop.
#
# The shape below is read verbatim from `impl Ord for SampledField` in
# crates/reify-ir/src/value.rs, where two live instances sit (the nested
# `cmp_floats` helper and the `axis_grids` leg). BOTH are outside the covered
# scope, so the gate is green on the real tree and this over-flag costs the
# tree nothing today — it would cost exactly two annotations if reify-ir were
# ever brought in scope.
# ===========================================================================
echo ""
echo "--- (hJ): the total_cmp().find().unwrap_or() over-flag is deliberate and escapable ---"

write_fixture <<'RS'
fn cmp_floats(a: &[f64], b: &[f64]) -> std::cmp::Ordering {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| x.total_cmp(y))
        .find(|o| !o.is_eq())
        .unwrap_or(std::cmp::Ordering::Equal)
}
RS
stage
assert "hJ1: the gate FLAGS a total_cmp-based comparator whose unwrap_or defaults an exhausted find (accepted over-flag, not the NaN hazard)" \
    _exits_with 1 bash "$GATE" --repo-root "$FIX"

write_fixture <<'RS'
fn cmp_floats(a: &[f64], b: &[f64]) -> std::cmp::Ordering {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| x.total_cmp(y))
        .find(|o| !o.is_eq())
        .unwrap_or(std::cmp::Ordering::Equal) // nan-safe:allow — total_cmp already; unwrap_or defaults an exhausted find, not a partial_cmp
}
RS
stage
assert "hJ2: ...and the sanctioned response is the escape, which clears it" \
    _exits_with 0 bash "$GATE" --repo-root "$FIX"

# ===========================================================================
# hK — the KEEP-SCOPED decision, pinned executably (task 5159).
#
# These crates/modules are OUT of SCOPE_PATHSPECS by RECORDED DECISION, not
# by oversight. The scope RULE ("the physical/geometric numeric solve path"),
# the 2026-08-20 per-site census, why widening today is not honestly
# executable, and the widening trigger are recorded ONCE, canonically, in
# docs/prds/compute-fea-hardening.md "Resolved design decision 9" — go there,
# not to a paraphrase here.
#
# EXACTLY WHAT THIS BLOCK PINS — read this before citing it as evidence:
#   1. hK1-hK4: an UNGUARDED hazard planted at each excluded path is NOT
#      flagged. This detects ONE thing — a widening of SCOPE_PATHSPECS that
#      brings that path in scope. That is the intended tripwire: the gate's
#      pathspecs, decision 9 and these pins are meant to fail together, and a
#      reviewer seeing one flip should be sent to decision 9's census table
#      and its four follow-up tickets before approving.
#   2. hK1-hK4 (second assert each): the path still EXISTS as a tracked file
#      in the REAL repo. Every other assertion here runs against the
#      synthetic $FIX repo and would keep passing against a path that had
#      been renamed or deleted — pinning a string, not a site. This leg is
#      what makes a crate split or module move fail loudly instead of
#      silently hollowing the block out.
#
# WHAT IT DOES *NOT* PIN: general census drift. A NEW unguarded site
# appearing in an already-excluded file (which is how the 2026-07-09 census
# went stale) leaves every assertion here green. Nothing in this suite
# re-runs the census; decision 9's file-level record is the authority, and
# re-measuring is a human/task job. Do not read a green hK as "the census is
# still accurate".
#
# ANTI-VACUITY: hK5 writes the BYTE-IDENTICAL hazard text to a COVERED path
# and requires exit 1. Without it, a typo in $HK_HAZARD would make all four
# exclusion assertions pass for the wrong reason and the pin would be
# worthless — the same failure mode block (hI) guards at the scan-set level.
# ===========================================================================
echo ""
echo "--- (hK): deliberately-excluded domains stay OUT of the gate's scan set ---"

# The one hazard line every hK assertion uses, written byte-identically to
# both the excluded paths (must NOT flag) and the covered path (MUST flag).
HK_HAZARD='pub fn s(v: &mut Vec<f64>) { v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)); }'

# write_hazard_at <repo-relative-path> — plant $HK_HAZARD at that path.
#
# Two-file writer: the COVERED crates/reify-fdm/src/lib.rs is always
# (re)created first, clean, so the scan set is never empty. Without it the
# gate would exit 2 per the (hI) contract and every "not flagged" assertion
# below would be testing the wrong thing — passing because the gate errored
# out, not because the path is out of scope. When <path> IS the covered file
# (hK5) it simply overwrites that clean content with the hazard.
write_hazard_at() {
    local rel="$1"
    rm -rf "$FIX/crates"
    mkdir -p "$FIX/crates/reify-fdm/src"
    printf 'pub fn covered_but_clean() {}\n' > "$FIX/crates/reify-fdm/src/lib.rs"
    mkdir -p "$FIX/$(dirname "$rel")"
    printf '%s\n' "$HK_HAZARD" > "$FIX/$rel"
    stage
}

# The deliberately-excluded set, as measured on 2026-08-20, SHRUNK from
# seven to five by task #6376 (which hardened reify-stdlib's analysis.rs and
# matrix.rs — block (hL)) and from five to four by task #6377 (which hardened
# reify-constraints — block (hM)). Those two tasks are the two halves of
# decision 9's widening trigger; with #6377 landed the trigger is FULLY
# FIRED, not half-fired. Only reify-eval and reify-ir remain class A here.
# Line numbers drift (that is the whole point of this block); the FILE-level
# record is what is authoritative here and in decision 9.
HK_EXCLUDED=(
    'crates/reify-eval/src/engine_build.rs'
    'crates/reify-eval/src/persistent_cache/eviction.rs'
    'crates/reify-eval/src/warm_pool.rs'
    'crates/reify-ir/src/value.rs'
)

_hk_i=0
for _hk_rel in "${HK_EXCLUDED[@]}"; do
    _hk_i=$((_hk_i + 1))
    write_hazard_at "$_hk_rel"
    assert "hK$_hk_i: $_hk_rel is OUT of scope by decision — an UNGUARDED hazard there is not flagged" \
        _exits_with 0 bash "$GATE" --repo-root "$FIX"
    # REAL-TREE leg: the assertion above is entirely synthetic ($FIX), so it
    # would keep passing against a path that no longer exists. Fail loudly on
    # a rename/move/delete instead, and send the reader to decision 9 to
    # re-site the row rather than to delete the pin.
    assert "hK$_hk_i: ...and $_hk_rel still exists as a tracked file in the real tree (census path not renamed — re-site it in decision 9, do not drop the pin)" \
        git -C "$REPO_ROOT" ls-files --error-unmatch "$_hk_rel"
done

# hK5 — ANTI-VACUITY CONTROL. Same bytes, covered path, must flag.
write_hazard_at 'crates/reify-fdm/src/lib.rs'
assert "hK5: CONTROL — the byte-identical hazard IS flagged at a COVERED path (so hK1-hK4 are not passing vacuously)" \
    _exits_with 1 bash "$GATE" --repo-root "$FIX"

# hK6 — the covered scope is still wired end-to-end: covered file, clean, green.
write_fixture <<'RS'
pub fn covered_but_clean() {}
RS
stage
assert "hK6: CONTROL — a clean covered file alone is exit 0 (scan set non-empty and scanned)" \
    _exits_with 0 bash "$GATE" --repo-root "$FIX"

# ===========================================================================
# hL — reify-stdlib is now COVERED (task #6376), the positive of (hK).
#
# (hK) can only ever detect that a path is OUT of scope. Widening the gate
# without this block would move reify-stdlib from "pinned excluded" to
# "pinned by nothing" — a silent narrowing later would go unnoticed. This is
# the other half: the crate is in scope AND the escape still works there.
#
# Why the crate moved, the widening trigger, and what stays
# excluded are recorded ONCE, canonically, in
# docs/prds/compute-fea-hardening.md "Resolved design decision 9" — go there,
# not to a paraphrase here.
# ===========================================================================
echo ""
echo "--- (hL): reify-stdlib is now IN the gate's scan set (task #6376) ---"

# hL1 — the path is genuinely in scope: an unguarded hazard there IS flagged.
write_hazard_at 'crates/reify-stdlib/src/analysis.rs'
assert "hL1: crates/reify-stdlib/src/analysis.rs is COVERED — an UNGUARDED hazard there IS flagged" \
    _exits_with 1 bash "$GATE" --repo-root "$FIX"

# hL2 — and the escape still works in the newly covered crate. Same
# two-file shape as write_hazard_at (clean covered file first, so the scan
# set is never empty and exit 2 can't fake a pass), with the annotation
# appended. stage() is called explicitly: the gate is `git ls-files`-hermetic,
# so an unstaged fixture would pass vacuously.
rm -rf "$FIX/crates"
mkdir -p "$FIX/crates/reify-fdm/src"
printf 'pub fn covered_but_clean() {}\n' > "$FIX/crates/reify-fdm/src/lib.rs"
mkdir -p "$FIX/crates/reify-stdlib/src"
printf '%s // nan-safe:allow — guarded upstream\n' "$HK_HAZARD" \
    > "$FIX/crates/reify-stdlib/src/analysis.rs"
stage
assert "hL2: ...and // nan-safe:allow still clears a site in the newly covered crate" \
    _exits_with 0 bash "$GATE" --repo-root "$FIX"

# hL3 — REAL-TREE leg, mirroring (hK)'s: the covered path still exists.
assert "hL3: ...and crates/reify-stdlib/src/analysis.rs still exists as a tracked file in the real tree" \
    git -C "$REPO_ROOT" ls-files --error-unmatch 'crates/reify-stdlib/src/analysis.rs'

# ===========================================================================
# hM — reify-constraints is now COVERED (task #6377), the second positive
# of (hK) and the OTHER half of decision 9's widening trigger.
#
# Same rationale as (hL): (hK) can only ever detect that a path is OUT of
# scope, so widening the gate without a positive pin would move the crate
# from "pinned excluded" to "pinned by nothing", and a silent narrowing
# later would go unnoticed.
#
# TWO paths are pinned here, not one. The 2026-08-20 census recorded
# reify-constraints as ONE gate-visible site (solver.rs) and missed cpsat.rs
# entirely; re-running the gate with the pathspec inserted reports both.
# Pinning only solver.rs would re-create exactly the blind spot task #6377
# found — the same census-staleness failure mode decision 9 already
# documents for 2026-07-09.
#
# Why the crate moved, what the fix was, and what stays excluded are
# recorded ONCE, canonically, in docs/prds/compute-fea-hardening.md
# "Resolved design decision 9" — go there, not to a paraphrase here.
# ===========================================================================
echo ""
echo "--- (hM): reify-constraints is now IN the gate's scan set (task #6377) ---"

# hM1 — solver.rs is genuinely in scope: an unguarded hazard there IS flagged.
write_hazard_at 'crates/reify-constraints/src/solver.rs'
assert "hM1: crates/reify-constraints/src/solver.rs is COVERED — an UNGUARDED hazard there IS flagged" \
    _exits_with 1 bash "$GATE" --repo-root "$FIX"

# hM2 — and so is cpsat.rs. Pinned explicitly BECAUSE the census missed it:
# a future narrowing that dropped cpsat.rs while keeping solver.rs would
# otherwise be invisible here.
write_hazard_at 'crates/reify-constraints/src/cpsat.rs'
assert "hM2: crates/reify-constraints/src/cpsat.rs is COVERED — an UNGUARDED hazard there IS flagged (the 2026-08-20 census missed this site)" \
    _exits_with 1 bash "$GATE" --repo-root "$FIX"

# hM3 — and the escape still works in the newly covered crate. Same two-file
# shape as (hL2)/write_hazard_at (clean covered file first, so the scan set is
# never empty and exit 2 can't fake a pass), with the annotation appended.
# stage() is called explicitly: the gate is `git ls-files`-hermetic, so an
# unstaged fixture would pass vacuously.
rm -rf "$FIX/crates"
mkdir -p "$FIX/crates/reify-fdm/src"
printf 'pub fn covered_but_clean() {}\n' > "$FIX/crates/reify-fdm/src/lib.rs"
mkdir -p "$FIX/crates/reify-constraints/src"
printf '%s // nan-safe:allow — guarded upstream\n' "$HK_HAZARD" \
    > "$FIX/crates/reify-constraints/src/solver.rs"
stage
assert "hM3: ...and // nan-safe:allow still clears a site in the newly covered crate" \
    _exits_with 0 bash "$GATE" --repo-root "$FIX"

# hM4/hM5 — REAL-TREE legs, mirroring (hK)'s and (hL3): both covered paths
# still exist, so a crate split or module move fails loudly here instead of
# silently hollowing this block out.
assert "hM4: ...and crates/reify-constraints/src/solver.rs still exists as a tracked file in the real tree" \
    git -C "$REPO_ROOT" ls-files --error-unmatch 'crates/reify-constraints/src/solver.rs'

assert "hM5: ...and crates/reify-constraints/src/cpsat.rs still exists as a tracked file in the real tree" \
    git -C "$REPO_ROOT" ls-files --error-unmatch 'crates/reify-constraints/src/cpsat.rs'

# ===========================================================================
# hN — the gate takes its lexer from the SIBLING scripts/lib_rust_production_view.sh
# (task 6202), not a stale embedded copy. Proven behaviourally: a gate copy
# beside a stub lib follows the stub, and a copy with no lib cannot scan.
# ===========================================================================
echo ""
echo "--- (hN): the gate's lexer comes from the sibling shared lib ---"
rm -rf "$FIX/crates"
mkdir -p "$DET_TMP/stub-lib-scripts" "$DET_TMP/no-lib-scripts"
# The historical raw-$0 view: no lexing and no test skipping.
cat > "$DET_TMP/stub-lib-scripts/lib_rust_production_view.sh" <<'STUB'
RUST_PRODUCTION_VIEW_AWK='{ code = $0; comment_tail = ""; c = code; n_open = gsub(/[{]/, "x", c); c = code; n_close = gsub(/[}]/, "x", c); depth += n_open - n_close }'
STUB
cp "$GATE" "$DET_TMP/stub-lib-scripts/"
cp "$GATE" "$DET_TMP/no-lib-scripts/"
HN_STUB_GATE="$DET_TMP/stub-lib-scripts/check-nan-safe-ordering.sh"
HN_NOLIB_GATE="$DET_TMP/no-lib-scripts/check-nan-safe-ordering.sh"

write_fixture <<'RS'
/// avoid partial_cmp(...).unwrap_or(Ordering::Equal) here; use total_cmp
fn s() {}
RS
stage
assert "hN1: positive control — the real gate does not flag a doc-comment mention" \
    _exits_with 0 bash "$GATE" --repo-root "$FIX"
assert "hN1: a gate copy beside a raw-\$0 stub lib DOES flag it — the verdict follows the sibling lib" \
    _exits_with 1 bash "$HN_STUB_GATE" --repo-root "$FIX"

write_fixture <<'RS'
pub fn nothing() {}
RS
stage
assert "hN2: a gate copy with NO sibling lib exits 2 (could not scan), never 1" \
    _exits_with 2 bash "$HN_NOLIB_GATE" --repo-root "$FIX"
assert "hN2: ...and its stderr names lib_rust_production_view.sh" \
    bash -c "bash '$HN_NOLIB_GATE' --repo-root '$FIX' 2>&1 1>/dev/null | grep -q 'lib_rust_production_view.sh'"
assert "hN3: the lib resolves relative to the gate script, not the CWD (run from /)" \
    _exits_with 0 bash -c "cd / && bash '$GATE' --repo-root '$FIX'"

test_summary
