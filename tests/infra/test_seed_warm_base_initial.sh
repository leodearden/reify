#!/usr/bin/env bash
# tests/infra/test_seed_warm_base_initial.sh
# Hermetic tests for scripts/seed-warm-base-initial.sh.
#
# PATH stubs:
#   cp         — real-recursive-copy variant: records argv; when REIFY_TEST_REFLINK_OK=1
#                strips --reflink=always and execs the real cp; else error+exit 1.
#                Both refresh-warm-base.sh (gen-dir copy) and warm-lane-preflight.sh
#                (reflink probe) use this stub — the real-recursive variant makes both work.
#   mountpoint — exit 0 when REIFY_TEST_MOUNTED=1; else exit 1.
#   Both record argv to CALLS_FILE.
#
# run_helper captures STDOUT, STDERR, and RC separately:
#   OUT     — captured stdout from the script
#   ERR_OUT — captured stderr from the script
#   RC      — exit code
#
# Blocks:
#   A — CLI guard: --help exits 0 with usage; unknown flag exits 2
#   F — merge-verify worktree validation (fail-closed, before any build)
#   B-seed — cold-build + refresh seeding: injected build cmd, base gen-dir created
#   C — build-failure fail-closed: failed/empty build → non-zero, no base seeded
#   B-e2e — full happy path: preflight gated, exits 0, stdout empty
#   E — failure propagation: not-mounted / not-reflink → non-zero at FS pre-check (before build)
#   H — stale foreign build-provenance sidecar: refresh's Step 2 refusal propagates,
#       the seed names the cold-seed remedy (only for a target that held a prior
#       build), and that remedy seeds the base
#   I — cold seed: a target/ absent or empty before Step 1 gets a sidecar naming
#       the tree the seed built, unless the build wrote its own
#   J — a non-cold target/ with no sidecar is refused before Step 1
#   K — rebased landing: with the default --landed-commit (HEAD), the gen is
#       stamped with the commit dark-factory pinned as built-at, which the real
#       refresh resolves from disk; a non-cold target's sidecar is not re-stamped
#   L — a cold seed whose HEAD tree a stale built-at pin contradicts is refused
#       before Step 1, naming the pin's deletion, and that remedy seeds the base
#
# Auto-discovered by tests/infra/run_all.sh via the test_*.sh glob.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/seed-warm-base-initial.sh"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || {
    echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"
    exit 1
}
# shellcheck source=tests/infra/test_helpers.sh
source "$SCRIPT_DIR/test_helpers.sh"

echo "=== scripts/seed-warm-base-initial.sh hermetic tests (task 4697) ==="

# ──────────────────────────────────────────────────────────────────────────────
# Shared temp state
# ──────────────────────────────────────────────────────────────────────────────
_TMPDIRS=()
cleanup() {
    for d in "${_TMPDIRS[@]+${_TMPDIRS[@]}}"; do rm -rf "$d"; done
}
trap cleanup EXIT

STUB_DIR="$(mktemp -d /tmp/test-seed-warm-base-stub-XXXXXX)"
_TMPDIRS+=("$STUB_DIR")

CALLS_FILE="$(mktemp /tmp/test-seed-warm-base-calls-XXXXXX)"
_TMPDIRS+=("$CALLS_FILE")

ERR_FILE="$(mktemp /tmp/test-seed-warm-base-err-XXXXXX)"
_TMPDIRS+=("$ERR_FILE")

# ── PATH stubs ─────────────────────────────────────────────────────────────────

# cp stub: real-recursive-copy variant.
#   - Records argv to CALLS_FILE.
#   - When REIFY_TEST_REFLINK_OK=1: strips --reflink=always and calls the real cp
#     (so refresh-warm-base.sh's gen-dir copy and preflight's probe both work).
#   - Otherwise: creates the destination dir (simulating partial copy) then exits 1.
_REAL_CP="$(command -v cp)"
cat > "$STUB_DIR/cp" << STUB_EOF
#!/usr/bin/env bash
echo "cp \$*" >> "\${REIFY_TEST_CALLS_FILE:-/dev/null}"
if [ "\${REIFY_TEST_REFLINK_OK:-}" = "1" ]; then
    args=()
    for a in "\$@"; do
        [ "\$a" = "--reflink=always" ] && continue
        args+=("\$a")
    done
    exec "${_REAL_CP}" "\${args[@]}"
fi
# Simulate partial failure: create destination dir before failing
_dst="\${!#}"
if [ -n "\$_dst" ]; then
    mkdir -p "\$_dst" 2>/dev/null || true
fi
echo "cp: failed to clone: Operation not supported" >&2
exit 1
STUB_EOF
chmod +x "$STUB_DIR/cp"

# mountpoint stub: exit 0 when REIFY_TEST_MOUNTED=1; else exit 1.
cat > "$STUB_DIR/mountpoint" << 'STUB_EOF'
#!/usr/bin/env bash
echo "mountpoint $*" >> "${REIFY_TEST_CALLS_FILE:-/dev/null}"
[ "${REIFY_TEST_MOUNTED:-}" = "1" ] && exit 0
exit 1
STUB_EOF
chmod +x "$STUB_DIR/mountpoint"

# ── run_helper ─────────────────────────────────────────────────────────────────
# Invokes the script under the stub PATH.
# Sets OUT (stdout), ERR_OUT (stderr), RC (exit code) as globals.
run_helper() {
    local rc=0
    > "$ERR_FILE"
    OUT="$(
        REIFY_TEST_CALLS_FILE="$CALLS_FILE" \
        PATH="$STUB_DIR:$PATH" \
            bash "$SCRIPT" "$@" 2>"$ERR_FILE"
    )" || rc=$?
    ERR_OUT="$(cat "$ERR_FILE")"
    RC=$rc
}

reset_calls() {
    > "$CALLS_FILE"
}

# mk_git_advancing <parent_dir>
# Creates a hermetic git worktree at <parent_dir>/lane with:
#   - a committed .placeholder (so `git status --untracked-files=no` is clean)
#   - a `target/` subdir (UNtracked, like Cargo target/)
# Prints the lane dir to stdout.
#
# Mirrors mk_git_advancing() in tests/infra/test_refresh_warm_base.sh.
mk_git_advancing() {
    local parent_dir="$1"
    local lane_dir="$parent_dir/lane"
    mkdir -p "$lane_dir"
    printf 'placeholder\n' > "$lane_dir/.placeholder"
    git -C "$lane_dir" init -q -b main
    git -C "$lane_dir" add -- .placeholder
    git -C "$lane_dir" \
        -c user.email="warm-lane-test@localhost" \
        -c user.name="Warm Lane Test" \
        -c commit.gpgsign=false \
        commit -q --no-verify -m "fixture: hermetic advancing lane"
    mkdir -p "$lane_dir/target"
    echo "$lane_dir"
}

# ──────────────────────────────────────────────────────────────────────────────
# Block A — CLI guard: --help, unknown flag
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block A: CLI guard ---"

# A1: --help exits 0 and prints usage on stderr
reset_calls
run_helper --help
assert "A1: --help exits 0" test "$RC" -eq 0
assert "A1: --help prints 'usage' or 'Usage' on stderr" \
    bash -c 'printf "%s\n" "$1" | grep -qi "usage"' _ "$ERR_OUT"

# A2: unknown flag exits 2
reset_calls
run_helper --unknown-flag-xyz
assert "A2: unknown flag exits 2" test "$RC" -eq 2

# ──────────────────────────────────────────────────────────────────────────────
# Block F — merge-verify worktree validation (fail-closed, before any build)
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block F: merge-verify worktree validation ---"

F_TMP="$(mktemp -d /tmp/test-seed-warm-base-f-XXXXXX)"
_TMPDIRS+=("$F_TMP")
F_MNT="$F_TMP/mount"
mkdir -p "$F_MNT"

# F1: non-existent --merge-verify directory exits non-zero with actionable stderr
reset_calls
run_helper --mount "$F_MNT" --merge-verify "$F_TMP/nonexistent/_merge-verify" \
    --build-cmd "true"
assert "F1: non-existent merge-verify exits non-zero" test "$RC" -ne 0
assert "F1: stderr names the missing merge-verify path" \
    bash -c 'printf "%s\n" "$1" | grep -qiE "merge.verify|_merge-verify"' _ "$ERR_OUT"

# F2: --merge-verify points at a real directory that is NOT inside a git worktree
# → exits non-zero with actionable stderr; must happen BEFORE any build
F2_NOT_GIT="$F_TMP/not-a-git-dir"
mkdir -p "$F2_NOT_GIT"

# Track whether the build-cmd ran (it should NOT if validation fails before it)
F2_BUILD_MARKER="$F_TMP/f2-build-ran"
reset_calls
run_helper --mount "$F_MNT" --merge-verify "$F2_NOT_GIT" \
    --build-cmd "touch '$F2_BUILD_MARKER'"
assert "F2: non-git merge-verify exits non-zero" test "$RC" -ne 0
assert "F2: stderr names the merge-verify issue" \
    bash -c 'printf "%s\n" "$1" | grep -qiE "merge.verify|_merge-verify|git.work.tree|worktree"' _ "$ERR_OUT"
assert "F2: build-cmd did NOT run (validation before build)" \
    test ! -f "$F2_BUILD_MARKER"

# ──────────────────────────────────────────────────────────────────────────────
# Block B-seed — cold-build + refresh seeding
# Uses real sibling scripts (refresh-warm-base.sh + warm-lane-preflight.sh)
# under PATH stubs (cp real-recursive-copy variant + mountpoint).
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block B-seed: cold-build + refresh seeding ---"

BS_TMP="$(mktemp -d /tmp/test-seed-warm-base-bseed-XXXXXX)"
_TMPDIRS+=("$BS_TMP")

# Build a hermetic _merge-verify git worktree (committed .placeholder → clean status;
# target/ as untracked subdir → satisfies refresh's inv.9 provenance guard).
BS_LANE="$(mk_git_advancing "$BS_TMP")"
BS_HEAD="$(git -C "$BS_LANE" rev-parse HEAD)"

# The "build cmd" is a fast fixture that populates <merge-verify>/target/
# (matches what a real cargo build --release would do, minus the hours).
BS_BUILD_CMD="mkdir -p target && printf 'x' > target/rustc"

# Mount dir (will be considered "mounted" via REIFY_TEST_MOUNTED=1)
BS_MNT="$BS_TMP/mount"
mkdir -p "$BS_MNT"

BS_BASE="$BS_MNT/base/target"

# B-seed-1: basic seeding exits 0 (build populates target/, refresh initializes base)
reset_calls
REIFY_TEST_MOUNTED=1 REIFY_TEST_REFLINK_OK=1 \
    run_helper \
    --mount "$BS_MNT" \
    --base-dir "$BS_BASE" \
    --merge-verify "$BS_LANE" \
    --build-cmd "$BS_BUILD_CMD" \
    --landed-commit "$BS_HEAD" \
    --rustflags "" \
    --invocation "sha256:bseed-test"
assert "B-seed-1: seeding exits 0" test "$RC" -eq 0

# B-seed-2: injected build command actually ran (marker file exists in target/)
assert "B-seed-2: injected build-cmd ran (target/rustc exists)" \
    test -f "$BS_LANE/target/rustc"

# B-seed-3: after seeding, <base-dir> is a symlink to a <base-dir>.gen.N dir
assert "B-seed-3: <base-dir> is a symlink after seeding" \
    bash -c '[ -L "$1" ]' _ "$BS_BASE"
assert "B-seed-3: <base-dir> symlink points to a <base>.gen.N dir" \
    bash -c '[ -L "$1" ] && readlink "$1" | grep -qE "[.]gen[.][0-9]+$"' _ "$BS_BASE"

# B-seed-4: base dir non-empty, contains the build content (resolved through symlink)
assert "B-seed-4: <base-dir> is non-empty (has build content)" \
    bash -c '[ -n "$(ls -A "$1" 2>/dev/null)" ]' _ "$BS_BASE"
assert "B-seed-4: target/rustc visible through the base symlink" \
    test -f "$BS_BASE/rustc"

# B-seed-5: sidecar stamps exist
assert "B-seed-5: <base-dir>.rustflags stamp exists" \
    test -f "${BS_BASE}.rustflags"
assert "B-seed-5: <base-dir>.invocation stamp exists" \
    test -f "${BS_BASE}.invocation"
assert "B-seed-5: invocation stamp matches --invocation value" \
    bash -c '[ "$(cat "$1.invocation")" = "sha256:bseed-test" ]' _ "$BS_BASE"

# B-seed-6: wrong --landed-commit causes non-zero exit (refresh inv.9 provenance guard propagated)
BS2_TMP="$(mktemp -d /tmp/test-seed-warm-base-bseed2-XXXXXX)"
_TMPDIRS+=("$BS2_TMP")
BS2_LANE="$(mk_git_advancing "$BS2_TMP")"
BS2_HEAD="$(git -C "$BS2_LANE" rev-parse HEAD)"
BS2_MNT="$BS2_TMP/mount"
mkdir -p "$BS2_MNT"
BS2_BASE="$BS2_MNT/base/target"

reset_calls
REIFY_TEST_MOUNTED=1 REIFY_TEST_REFLINK_OK=1 \
    run_helper \
    --mount "$BS2_MNT" \
    --base-dir "$BS2_BASE" \
    --merge-verify "$BS2_LANE" \
    --build-cmd "mkdir -p target && printf 'x' > target/rustc" \
    --landed-commit "0000000000000000000000000000000000000000" \
    --rustflags "" \
    --invocation "test"
assert "B-seed-6: wrong --landed-commit exits non-zero (refresh inv.9 guard fires)" \
    test "$RC" -ne 0
assert "B-seed-6: no base seeded on provenance guard failure" \
    test ! -L "$BS2_BASE"

# ──────────────────────────────────────────────────────────────────────────────
# Block C — build-failure fail-closed
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block C: build-failure fail-closed ---"

C_TMP="$(mktemp -d /tmp/test-seed-warm-base-c-XXXXXX)"
_TMPDIRS+=("$C_TMP")
C_MNT="$C_TMP/mount"
mkdir -p "$C_MNT"

# C1: failing build cmd (exit 1) → script exits non-zero + actionable stderr,
#     refresh NOT reached, no base seeded
C_LANE="$(mk_git_advancing "$C_TMP")"
C_HEAD="$(git -C "$C_LANE" rev-parse HEAD)"
C_BASE="$C_MNT/base/target"

reset_calls
REIFY_TEST_MOUNTED=1 REIFY_TEST_REFLINK_OK=1 \
    run_helper \
    --mount "$C_MNT" \
    --base-dir "$C_BASE" \
    --merge-verify "$C_LANE" \
    --build-cmd "exit 1" \
    --landed-commit "$C_HEAD" \
    --rustflags "" \
    --invocation "test"
assert "C1: failing build-cmd exits non-zero" test "$RC" -ne 0
assert "C1: stderr mentions build failure" \
    bash -c 'printf "%s\n" "$1" | grep -qiE "build|failed|cold"' _ "$ERR_OUT"
assert "C1: no base seeded (no symlink, no gen dir)" \
    test ! -L "$C_BASE"
assert "C1: no <base>.gen.* dir created (refresh not reached)" \
    bash -c '_n=0; for _g in "${1}".gen.*; do [ -e "$_g" ] && _n=$((_n+1)); done; [ "$_n" -eq 0 ]' _ "$C_BASE"
assert "C1: no <base>.rustflags stamp (refresh not reached)" \
    test ! -f "${C_BASE}.rustflags"

# C2: build succeeds but leaves target/ empty → script exits non-zero,
#     no base seeded (empty-target guard before refresh)
C2_TMP="$(mktemp -d /tmp/test-seed-warm-base-c2-XXXXXX)"
_TMPDIRS+=("$C2_TMP")
C2_MNT="$C2_TMP/mount"
mkdir -p "$C2_MNT"
C2_LANE="$(mk_git_advancing "$C2_TMP")"
C2_HEAD="$(git -C "$C2_LANE" rev-parse HEAD)"
C2_BASE="$C2_MNT/base/target"

reset_calls
REIFY_TEST_MOUNTED=1 REIFY_TEST_REFLINK_OK=1 \
    run_helper \
    --mount "$C2_MNT" \
    --base-dir "$C2_BASE" \
    --merge-verify "$C2_LANE" \
    --build-cmd "mkdir -p target" \
    --landed-commit "$C2_HEAD" \
    --rustflags "" \
    --invocation "test"
assert "C2: empty-target build exits non-zero" test "$RC" -ne 0
assert "C2: stderr mentions empty target/" \
    bash -c 'printf "%s\n" "$1" | grep -qiE "empty|target"' _ "$ERR_OUT"
assert "C2: no base seeded on empty target/ (no symlink)" \
    test ! -L "$C2_BASE"

# ──────────────────────────────────────────────────────────────────────────────
# Block B-e2e — full happy path: preflight gated, user-observable signal
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block B-e2e: full happy path with preflight gate ---"

BE_TMP="$(mktemp -d /tmp/test-seed-warm-base-be-XXXXXX)"
_TMPDIRS+=("$BE_TMP")

BE_LANE="$(mk_git_advancing "$BE_TMP")"
BE_HEAD="$(git -C "$BE_LANE" rev-parse HEAD)"
BE_MNT="$BE_TMP/mount"
mkdir -p "$BE_MNT"
BE_BASE="$BE_MNT/base/target"

# B-e2e-1: full happy path exits 0 (build + refresh + preflight all pass)
reset_calls
REIFY_TEST_MOUNTED=1 REIFY_TEST_REFLINK_OK=1 \
    RUSTFLAGS="" \
    run_helper \
    --mount "$BE_MNT" \
    --base-dir "$BE_BASE" \
    --merge-verify "$BE_LANE" \
    --build-cmd "mkdir -p target && printf 'x' > target/rustc" \
    --landed-commit "$BE_HEAD" \
    --rustflags "" \
    --invocation "sha256:be2e-test"
assert "B-e2e-1: full happy path exits 0" test "$RC" -eq 0

# B-e2e-2: preflight reported its own "all checks passed" line on stderr.
# Use the preflight-specific prefix so the assertion proves preflight ran, not just
# the seed script's own final summary (which also contains "all checks passed").
assert "B-e2e-2: 'warm-lane-preflight: all checks passed' on stderr (preflight ran)" \
    bash -c 'printf "%s\n" "$1" | grep -qi "warm-lane-preflight: all checks passed"' _ "$ERR_OUT"

# B-e2e-3: stdout is empty (all diagnostics on stderr)
assert "B-e2e-3: stdout is empty" \
    bash -c '[ -z "$1" ]' _ "$OUT"

# B-e2e-4: base dir is a valid symlink with content
assert "B-e2e-4: base dir is a symlink after full seeding" \
    bash -c '[ -L "$1" ]' _ "$BE_BASE"
assert "B-e2e-4: base dir non-empty (has build content)" \
    bash -c '[ -n "$(ls -A "$1" 2>/dev/null)" ]' _ "$BE_BASE"

# ──────────────────────────────────────────────────────────────────────────────
# Block E — failure propagation: preflight check failures → non-zero exit
# Signal not falsely green when preflight checks fail.
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block E: failure propagation (preflight check failures) ---"

E_TMP="$(mktemp -d /tmp/test-seed-warm-base-e-XXXXXX)"
_TMPDIRS+=("$E_TMP")

# E1: not mounted (REIFY_TEST_MOUNTED unset) → script exits non-zero at the FS
#     pre-check (Step 0b) before the cold build even starts.
E_LANE="$(mk_git_advancing "$E_TMP")"
E_HEAD="$(git -C "$E_LANE" rev-parse HEAD)"
E_MNT="$E_TMP/mount"
mkdir -p "$E_MNT"
E_BASE="$E_MNT/base/target"

reset_calls
REIFY_TEST_MOUNTED="" REIFY_TEST_REFLINK_OK=1 \
    RUSTFLAGS="" \
    run_helper \
    --mount "$E_MNT" \
    --base-dir "$E_BASE" \
    --merge-verify "$E_LANE" \
    --build-cmd "mkdir -p target && printf 'x' > target/rustc" \
    --landed-commit "$E_HEAD" \
    --rustflags "" \
    --invocation "sha256:e1-test"
assert "E1: not-mounted → script exits non-zero (FS pre-check fires before build)" \
    test "$RC" -ne 0
assert "E1: build-cmd did NOT run (pre-check aborts before Step 1)" \
    test ! -f "$E_LANE/target/rustc"

# E2: not reflink-capable (REIFY_TEST_REFLINK_OK=0) → script exits non-zero at
#     the FS pre-check reflink probe (Step 0b), before the cold build starts.
E2_TMP="$(mktemp -d /tmp/test-seed-warm-base-e2-XXXXXX)"
_TMPDIRS+=("$E2_TMP")
E2_LANE="$(mk_git_advancing "$E2_TMP")"
E2_HEAD="$(git -C "$E2_LANE" rev-parse HEAD)"
E2_MNT="$E2_TMP/mount"
mkdir -p "$E2_MNT"
E2_BASE="$E2_MNT/base/target"

# With REIFY_TEST_REFLINK_OK=0 the cp stub fails on the pre-check reflink probe,
# so the script exits non-zero before the cold build starts.
reset_calls
REIFY_TEST_MOUNTED=1 REIFY_TEST_REFLINK_OK=0 \
    RUSTFLAGS="" \
    run_helper \
    --mount "$E2_MNT" \
    --base-dir "$E2_BASE" \
    --merge-verify "$E2_LANE" \
    --build-cmd "mkdir -p target && printf 'x' > target/rustc" \
    --landed-commit "$E2_HEAD" \
    --rustflags "" \
    --invocation "sha256:e2-test"
assert "E2: not-reflink-capable → script exits non-zero (FS pre-check fires before build)" \
    test "$RC" -ne 0
assert "E2: build-cmd did NOT run (pre-check aborts before Step 1)" \
    test ! -f "$E2_LANE/target/rustc"

# ──────────────────────────────────────────────────────────────────────────────
# Block G — RUSTFLAGS divergence: provenance + preflight coherence
# Exercises the case where --rustflags VALUE differs from ambient RUSTFLAGS env.
# Verifies that the script exports the resolved value so all three consumers
# (cold build, refresh stamp, preflight Check 5) observe one effective RUSTFLAGS.
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block G: RUSTFLAGS divergence provenance coherence ---"

G_TMP="$(mktemp -d /tmp/test-seed-warm-base-g-XXXXXX)"
_TMPDIRS+=("$G_TMP")

G_LANE="$(mk_git_advancing "$G_TMP")"
G_HEAD="$(git -C "$G_LANE" rev-parse HEAD)"
G_MNT="$G_TMP/mount"
mkdir -p "$G_MNT"
G_BASE="$G_MNT/base/target"

# Build-cmd: records the effective RUSTFLAGS into target/rustflags-seen, then
# creates a target/rustc marker.  This lets G2/G4 verify the build compiled
# with the REQUESTED value, not the ambient sentinel.
G_BUILD_CMD='mkdir -p target && printf "%s" "${RUSTFLAGS:-}" > target/rustflags-seen && printf x > target/rustc'

# Run with ambient RUSTFLAGS set to a wrong sentinel, while --rustflags passes
# a different value.  After the fix the script exports the resolved value so all
# three consumers (build, refresh stamp, preflight) agree on "-Cdebuginfo=2".
reset_calls
REIFY_TEST_MOUNTED=1 REIFY_TEST_REFLINK_OK=1 \
    RUSTFLAGS="-Cambient-SHOULD-NOT-BE-USED" \
    run_helper \
    --mount "$G_MNT" \
    --base-dir "$G_BASE" \
    --merge-verify "$G_LANE" \
    --build-cmd "$G_BUILD_CMD" \
    --landed-commit "$G_HEAD" \
    --rustflags "-Cdebuginfo=2" \
    --invocation "sha256:g-test"

# G1: run exits 0 (all three consumers agreed)
assert "G1: RUSTFLAGS-divergence run exits 0" test "$RC" -eq 0

# G2: the cold build saw the REQUESTED flags, not the ambient sentinel
assert "G2: build compiled with --rustflags value (not ambient sentinel)" \
    bash -c '[ "$(cat "$1/target/rustflags-seen")" = "-Cdebuginfo=2" ]' _ "$G_LANE"

# G3: the base stamp contains the requested flags
assert "G3: <base-dir>.rustflags stamp contains requested flags" \
    bash -c '[ "$(cat "${1}.rustflags")" = "-Cdebuginfo=2" ]' _ "$G_BASE"

# G4: provenance coherence — stamp matches what build actually compiled with
assert "G4: rustflags stamp == rustflags-seen (provenance coherence inv.9/D4)" \
    bash -c '[ "$(cat "${1}.rustflags")" = "$(cat "${2}/target/rustflags-seen")" ]' \
    _ "$G_BASE" "$G_LANE"

# G5: preflight Check 5 matched despite ambient divergence → all checks passed
assert "G5: 'warm-lane-preflight: all checks passed' on stderr (Check 5 matched)" \
    bash -c 'printf "%s\n" "$1" | grep -qi "warm-lane-preflight: all checks passed"' _ "$ERR_OUT"

# ──────────────────────────────────────────────────────────────────────────────
# Block H — stale foreign build-provenance sidecar
# A <merge-verify>/target left by an earlier merge verify keeps that verify's
# reify-verify-attempt.json, and a cold build does not replace it.  When the
# sidecar names another tree, refresh's built-tree guard refuses Step 2.  The
# seed alone knows a cold seed was intended, so it must name the cold-seed
# remedy (remove target/), and that remedy must work end to end.
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block H: stale foreign build-provenance sidecar ---"

H_TMP="$(mktemp -d /tmp/test-seed-warm-base-h-XXXXXX)"
_TMPDIRS+=("$H_TMP")

H_LANE="$(mk_git_advancing "$H_TMP")"
H_HEAD="$(git -C "$H_LANE" rev-parse HEAD)"
H_MNT="$H_TMP/mount"
mkdir -p "$H_MNT"
H_BASE="$H_MNT/base/target"

# A tree that exists in the repo and is not HEAD^{tree}: what an earlier merge
# verify of some other commit would have stamped.  Body shape: sidecar_body() in
# tests/infra/refresh_warm_base_harness.py.
H_BLOB="$(printf 'candidate\n' | git -C "$H_LANE" hash-object -w --stdin)"
H_FOREIGN_TREE="$(printf '100644 blob %s\tcandidate.txt\n' "$H_BLOB" | git -C "$H_LANE" mktree)"
H_SIDECAR="$H_LANE/target/reify-verify-attempt.json"
printf '{"tree_oid":"%s","profiles":"debug release","timestamp":"2026-11-01T06:20:01Z"}\n' \
    "$H_FOREIGN_TREE" > "$H_SIDECAR"

# Like `cargo build --release`, this build command never touches the sidecar.
H_BUILD_CMD="mkdir -p target && printf 'x' > target/rustc"

# One definition of the run, so H6's re-run is the identical invocation.
# The optional argument overrides --landed-commit (H7's wrong-commit refusal).
run_h_seed() {
    reset_calls
    REIFY_TEST_MOUNTED=1 REIFY_TEST_REFLINK_OK=1 RUSTFLAGS="" \
        run_helper \
        --mount "$H_MNT" \
        --base-dir "$H_BASE" \
        --merge-verify "$H_LANE" \
        --build-cmd "$H_BUILD_CMD" \
        --landed-commit "${1:-$H_HEAD}" \
        --rustflags "" \
        --invocation "sha256:h-test"
}

run_h_seed

# H1: refresh's refusal propagates as a non-zero exit
assert "H1: foreign sidecar → Step 2 refusal exits non-zero" test "$RC" -ne 0

# H2: the build left the sidecar in place (the premise of the whole block)
assert "H2: sidecar survived the cold build" test -f "$H_SIDECAR"

# H3: nothing was seeded
assert "H3: no base seeded (no symlink)" test ! -L "$H_BASE"
assert "H3: no <base>.gen.* dir created" \
    bash -c '_n=0; for _g in "${1}".gen.*; do [ -e "$_g" ] && _n=$((_n+1)); done; [ "$_n" -eq 0 ]' _ "$H_BASE"
assert "H3: no <base>.rustflags stamp" test ! -f "${H_BASE}.rustflags"

# H4: refresh's own refusal is on stderr, above the seed's context
assert "H4: stderr carries refresh's built-tree refusal" \
    bash -c 'printf "%s\n" "$1" | grep -qF -- "built from a different tree"' _ "$ERR_OUT"
assert "H4: stderr carries the seed's own Step 2 refusal line" \
    bash -c 'printf "%s\n" "$1" | grep -qF -- "Step 2 refused"' _ "$ERR_OUT"

# H5: the seed's own remedy, as the literal copyable command.  The seed echoes
# "$MERGE_VERIFY/target" in its Step 2 info lines, so the path alone would pass
# vacuously; refresh never prints `rm -rf`, so only the seed's branch can match.
assert "H5: stderr names the cold-seed remedy: rm -rf \"<merge-verify>/target\"" \
    bash -c 'printf "%s\n" "$1" | grep -qF -- "rm -rf \"$2/target\""' _ "$ERR_OUT" "$H_LANE"

# H6: the remedy works — remove target/, re-run, and the base is seeded + validated
rm -rf "$H_LANE/target"
run_h_seed
assert "H6: after the remedy the identical re-run exits 0" test "$RC" -eq 0
assert "H6: re-run seeded <base-dir> (symlink)" \
    bash -c '[ -L "$1" ]' _ "$H_BASE"
assert "H6: 'warm-lane-preflight: all checks passed' on stderr (preflight ran)" \
    bash -c 'printf "%s\n" "$1" | grep -qF -- "warm-lane-preflight: all checks passed"' _ "$ERR_OUT"

# H7: a refusal of the seed's OWN cold build must not offer to delete that build.
# The seed stamps what it built from an absent target/ (Block I), so a stamp exists
# on this refusal too; but a wrong --landed-commit is refused by refresh's
# HEAD-mismatch guard, which removing target/ cannot cure.  So the remedy follows
# "target/ held a prior build before Step 1", not "a stamp exists".  The seed still
# prints its refusal line.  The remedy pattern is H5's, so H5 proves the seed does
# print it for a prior build.
rm -rf "$H_LANE/target"
run_h_seed "0000000000000000000000000000000000000000"
assert "H7: wrong --landed-commit exits non-zero" test "$RC" -ne 0
assert "H7: premise: the seed stamped its own cold build before Step 2" test -f "$H_SIDECAR"
assert "H7: stderr still carries the seed's own Step 2 refusal line" \
    bash -c 'printf "%s\n" "$1" | grep -qF -- "Step 2 refused"' _ "$ERR_OUT"
assert "H7: no cold-seed remedy for the seed's own cold build" \
    bash -c '! printf "%s\n" "$1" | grep -qF -- "rm -rf \"$2/target\""' _ "$ERR_OUT" "$H_LANE"

# ── shared by Blocks I and J ─────────────────────────────────────────────────
# run_seed_default_commit <lane> <mount> <build-cmd>: a mounted, reflink-capable
# run with no --landed-commit, so the seed resolves it to <lane>'s HEAD.
run_seed_default_commit() {
    reset_calls
    REIFY_TEST_MOUNTED=1 REIFY_TEST_REFLINK_OK=1 RUSTFLAGS="" \
        run_helper \
        --mount "$2" \
        --base-dir "$2/base/target" \
        --merge-verify "$1" \
        --build-cmd "$3" \
        --rustflags "" \
        --invocation "sha256:seed-default-commit"
}

# sidecar_tree_oid <sidecar>: the tree_oid it records; fails unless it is JSON.
sidecar_tree_oid() {
    python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["tree_oid"])' "$1"
}

# ──────────────────────────────────────────────────────────────────────────────
# Block I — a cold seed stamps its own build
# refresh refuses a target with no reify-verify-attempt.json.  A target/ that is
# absent or empty before Step 1 holds only what the seed itself built from HEAD,
# so the seed records that tree when the build left no sidecar, and keeps the
# build's own sidecar when it wrote one.
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block I: a cold seed stamps its own build ---"

I_TMP="$(mktemp -d /tmp/test-seed-warm-base-i-XXXXXX)"
_TMPDIRS+=("$I_TMP")
I_LANE="$(mk_git_advancing "$I_TMP")"
I_MNT="$I_TMP/mount"
mkdir -p "$I_MNT"
I_SIDECAR="$I_LANE/target/reify-verify-attempt.json"

assert "I1: premise: <merge-verify>/target is empty before the run" \
    bash -c '[ -d "$1" ] && [ -z "$(ls -A "$1")" ]' _ "$I_LANE/target"
run_seed_default_commit "$I_LANE" "$I_MNT" "mkdir -p target && printf 'x' > target/rustc"
assert "I1: cold seed exits 0" test "$RC" -eq 0
assert "I1: cold seed seeded <base-dir> (symlink)" test -L "$I_MNT/base/target"
assert "I1: the seed left a build-provenance sidecar in <merge-verify>/target" \
    test -f "$I_SIDECAR"
I1_TREE="$(sidecar_tree_oid "$I_SIDECAR" 2>/dev/null || true)"
assert "I1: the sidecar names the tree the seed built (HEAD:)" \
    test "$I1_TREE" = "$(git -C "$I_LANE" rev-parse HEAD:)"

# I2: a build that writes its own sidecar keeps it byte-for-byte.
I2_TMP="$(mktemp -d /tmp/test-seed-warm-base-i2-XXXXXX)"
_TMPDIRS+=("$I2_TMP")
I2_LANE="$(mk_git_advancing "$I2_TMP")"
I2_MNT="$I2_TMP/mount"
mkdir -p "$I2_MNT"
I2_OWN="$I2_TMP/build-own-sidecar.json"
printf '{"tree_oid":"%s","profiles":"release","timestamp":"2026-11-02T03:04:05Z"}\n' \
    "$(git -C "$I2_LANE" rev-parse HEAD:)" > "$I2_OWN"
run_seed_default_commit "$I2_LANE" "$I2_MNT" \
    "mkdir -p target && printf 'x' > target/rustc && cat '$I2_OWN' > target/reify-verify-attempt.json"
assert "I2: a cold seed whose build stamped itself exits 0" test "$RC" -eq 0
assert "I2: the build's own sidecar is kept byte-for-byte" \
    cmp -s "$I2_OWN" "$I2_LANE/target/reify-verify-attempt.json"

# ──────────────────────────────────────────────────────────────────────────────
# Block J — a non-cold target/ with no sidecar is refused before Step 1
# refresh would refuse it after the multi-hour build, so the seed refuses first,
# as Step 0b does for the preflight's mount checks.
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block J: a non-cold unstamped target/ is refused before the build ---"

J_TMP="$(mktemp -d /tmp/test-seed-warm-base-j-XXXXXX)"
_TMPDIRS+=("$J_TMP")
J_LANE="$(mk_git_advancing "$J_TMP")"
J_MNT="$J_TMP/mount"
mkdir -p "$J_MNT"
J_BASE="$J_MNT/base/target"
J_MARKER="$J_TMP/j-build-ran"
printf 'prior build\n' > "$J_LANE/target/rustc"

run_seed_default_commit "$J_LANE" "$J_MNT" \
    "touch '$J_MARKER' && mkdir -p target && printf 'x' > target/rustc"
assert "J1: a non-cold target/ with no sidecar exits non-zero" test "$RC" -ne 0
assert "J2: build-cmd did NOT run (refused before Step 1)" test ! -e "$J_MARKER"
assert "J3: no base seeded (no symlink)" test ! -L "$J_BASE"
assert "J3: no <base>.gen.* entry created" \
    bash -c '_n=0; for _g in "${1}".gen.*; do { [ -e "$_g" ] || [ -L "$_g" ]; } && _n=$((_n+1)); done; [ "$_n" -eq 0 ]' _ "$J_BASE"
assert "J4: stderr names the missing sidecar's path" \
    bash -c 'printf "%s\n" "$1" | grep -qF -- "$2/target/reify-verify-attempt.json"' _ "$ERR_OUT" "$J_LANE"
assert "J4: stderr names the cold-seed remedy: rm -rf \"<merge-verify>/target\"" \
    bash -c 'printf "%s\n" "$1" | grep -qF -- "rm -rf \"$2/target\""' _ "$ERR_OUT" "$J_LANE"

# ──────────────────────────────────────────────────────────────────────────────
# Block K — rebased landing: the gen is stamped with the pinned built-at commit
# _merge-verify built and verified candidate X, then was reset to L, a rebase of
# X onto main whose tree differs; dark-factory pins X.  The seed passes HEAD (L)
# and the real refresh resolves X from the pin on disk.
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block K: rebased landing stamps the pinned built-at commit ---"

# dark_factory 6696's contract: the commit _merge-verify's target was built and verified at.
BUILT_AT_PIN_REF="refs/dark-factory/warm-base/merge-verify-built-at"

# _commit_units <lane> <text>: commit units.md holding <text>; prints the new HEAD.
_commit_units() {
    printf '%s\n' "$2" > "$1/units.md"
    git -C "$1" add -- units.md
    git -C "$1" \
        -c user.email="warm-lane-test@localhost" \
        -c user.name="Warm Lane Test" \
        -c commit.gpgsign=false \
        commit -q --no-verify -m "fixture: units $2"
    git -C "$1" rev-parse HEAD
}

# mk_rebased_merge_verify <parent_dir>
# A _merge-verify worktree after a rebased landing: main holds A then L, and X,
# a candidate commit off A that main does not contain, has a tree other than L's.
# The worktree is clean at L; target/ holds an artifact and a sidecar naming X's
# tree (body shape: sidecar_body() in tests/infra/refresh_warm_base_harness.py);
# BUILT_AT_PIN_REF names X. Prints the lane dir.
mk_rebased_merge_verify() {
    local lane="$1/lane" a x
    mkdir -p "$lane"
    git -C "$lane" init -q -b main
    a="$(_commit_units "$lane" v1)"
    x="$(_commit_units "$lane" v2-candidate)"
    git -C "$lane" reset -q --hard "$a"
    _commit_units "$lane" v2-landed >/dev/null
    git -C "$lane" update-ref "$BUILT_AT_PIN_REF" "$x"
    mkdir -p "$lane/target"
    printf 'warm artifact\n' > "$lane/target/rustc"
    printf '{"tree_oid":"%s","profiles":"debug release","timestamp":"2026-11-01T06:20:01Z"}\n' \
        "$(git -C "$lane" rev-parse "$x^{tree}")" > "$lane/target/reify-verify-attempt.json"
    echo "$lane"
}

K_TMP="$(mktemp -d /tmp/test-seed-warm-base-k-XXXXXX)"
_TMPDIRS+=("$K_TMP")
K_LANE="$(mk_rebased_merge_verify "$K_TMP")"
K_X="$(git -C "$K_LANE" rev-parse "$BUILT_AT_PIN_REF")"
K_MNT="$K_TMP/mount"
mkdir -p "$K_MNT"
K_BASE="$K_MNT/base/target"
K_SIDECAR_BEFORE="$K_TMP/sidecar-before.json"
cat "$K_LANE/target/reify-verify-attempt.json" > "$K_SIDECAR_BEFORE"
assert "K1: premise: the pinned commit is not on main" \
    bash -c '! git -C "$1" merge-base --is-ancestor "$2" refs/heads/main' _ "$K_LANE" "$K_X"

run_seed_default_commit "$K_LANE" "$K_MNT" "printf 'y' > target/added-by-build"
assert "K1: the rebased landing seeds and exits 0" test "$RC" -eq 0
assert "K1: 'warm-lane-preflight: all checks passed' on stderr (preflight ran)" \
    bash -c 'printf "%s\n" "$1" | grep -qF -- "warm-lane-preflight: all checks passed"' _ "$ERR_OUT"
assert "K1: the live gen's .basecommit is the pinned built-at commit" \
    bash -c '[ -L "$1" ] && [ "$(cat "$(readlink "$1").basecommit")" = "$2" ]' _ "$K_BASE" "$K_X"
assert "K2: the non-cold target's own sidecar is unchanged (not re-stamped)" \
    cmp -s "$K_SIDECAR_BEFORE" "$K_LANE/target/reify-verify-attempt.json"

# ──────────────────────────────────────────────────────────────────────────────
# Block L — a cold seed against a stale built-at pin is refused before Step 1
# The pin lives in the shared .git, so it outlives a removed target/ (Block H's
# own remedy).  It then names X, whose tree is not HEAD's, which the cold build
# builds; Step 2 would refuse that build against the pin after the multi-hour
# build, so the seed refuses first, and refresh names the cure.
# ──────────────────────────────────────────────────────────────────────────────
echo ""
echo "--- Block L: a cold seed against a stale built-at pin is refused before the build ---"

L_TMP="$(mktemp -d /tmp/test-seed-warm-base-l-XXXXXX)"
_TMPDIRS+=("$L_TMP")
L_LANE="$(mk_rebased_merge_verify "$L_TMP")"
rm -rf "$L_LANE/target"
L_MNT="$L_TMP/mount"
mkdir -p "$L_MNT"
L_BASE="$L_MNT/base/target"
L_MARKER="$L_TMP/l-build-ran"
L_BUILD_CMD="touch '$L_MARKER' && mkdir -p target && printf 'x' > target/rustc"
assert "L1: premise: the pin names a tree other than HEAD's" \
    bash -c '[ "$(git -C "$1" rev-parse "$2^{tree}")" != "$(git -C "$1" rev-parse HEAD:)" ]' \
    _ "$L_LANE" "$BUILT_AT_PIN_REF"

run_seed_default_commit "$L_LANE" "$L_MNT" "$L_BUILD_CMD"
assert "L1: a cold seed against a stale pin exits non-zero" test "$RC" -ne 0
assert "L2: build-cmd did NOT run (refused before Step 1)" test ! -e "$L_MARKER"
assert "L2: no sidecar was stamped" test ! -e "$L_LANE/target/reify-verify-attempt.json"
assert "L3: no base seeded (no symlink)" test ! -L "$L_BASE"
assert "L3: no <base>.gen.* entry created" \
    bash -c '_n=0; for _g in "${1}".gen.*; do { [ -e "$_g" ] || [ -L "$_g" ]; } && _n=$((_n+1)); done; [ "$_n" -eq 0 ]' _ "$L_BASE"
assert "L4: stderr names the stale pin's deletion as the remedy" \
    bash -c 'printf "%s\n" "$1" | grep -qF -- "git -C \"$2\" update-ref -d $3"' _ "$ERR_OUT" "$L_LANE" "$BUILT_AT_PIN_REF"

# L5: the remedy works — delete the pin, re-run, and the cold seed is stamped HEAD
git -C "$L_LANE" update-ref -d "$BUILT_AT_PIN_REF"
run_seed_default_commit "$L_LANE" "$L_MNT" "$L_BUILD_CMD"
assert "L5: after the remedy the identical re-run exits 0" test "$RC" -eq 0
assert "L5: the live gen's .basecommit is HEAD" \
    bash -c '[ -L "$1" ] && [ "$(cat "$(readlink "$1").basecommit")" = "$(git -C "$2" rev-parse HEAD)" ]' \
    _ "$L_BASE" "$L_LANE"

test_summary
