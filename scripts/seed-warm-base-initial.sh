#!/usr/bin/env bash
# scripts/seed-warm-base-initial.sh — One-shot operator script that stands up the
# rolling warm base at <mount>/base/target and proves it valid with the preflight
# checker.  This is the R4 activation step: run once per host as part of the
# #4665 deploy maintenance window, AFTER provision-warm-lane-fs.sh (R2) and
# relocate-worktrees-to-warm-lane.sh (R3) have completed.
#
# Usage:
#   scripts/seed-warm-base-initial.sh [OPTIONS]
#
# 3-step choreography (runbook):
#   1. Cold-build the _merge-verify worktree's target/ (the advancing source):
#        cd <merge-verify> && scripts/canon_run.py exec -- bash -c 'cargo build --release'
#      This is the only full cold build — lane clones are reflinked from it. It runs
#      through the tree's canonical-build-path primitive, so the base is built under
#      the host's cache policy (canonical-build-path PRD decision 9).
#   2. Refresh the gen-dir base (initialize <mount>/base/target):
#        scripts/refresh-warm-base.sh --landed-commit <HEAD> \
#          --rustflags "$RUSTFLAGS" --invocation "$INVOCATION" \
#          <merge-verify>/target <mount>/base/target
#   3. Run the preflight checker to validate all 5 checks pass:
#        scripts/warm-lane-preflight.sh --mount <mount> \
#          --base-dir <mount>/base/target --invocation "$INVOCATION"
#
# Fail-closed ordering: validate _merge-verify worktree → require a build stamp
# on a prior build, or refresh's acceptance of HEAD's tree for a cold one →
# cold-build → assert target/ non-empty → stamp a cold build →
# refresh-warm-base → warm-lane-preflight.
# The script's exit status is the preflight result.  A base is NEVER seeded
# from a failed or empty build.
#
# Build stamp: refresh-warm-base.sh's inv.9 built-tree guard (added by #9765)
# refuses Step 2 unless <merge-verify>/target/reify-verify-attempt.json exists and
# names the tree the target was built from.
#   - Cold seed: a target/ absent or empty before Step 1 holds only what Step 1
#     builds from HEAD, so when the build leaves no stamp the seed writes one
#     naming HEAD's tree (profiles "": the build command is arbitrary).  Before
#     the build, `refresh-warm-base.sh --check-build-tree` must accept HEAD's
#     tree; a built-at pin outliving the target/ it described names another
#     tree, and the seed refuses rather than build what Step 2 would refuse.
#   - Prior build: a target/ left by an earlier merge verify keeps that verify's
#     stamp, which a cold `cargo build --release` neither rewrites nor matches (it
#     does not rebuild the debug artifacts the stamp describes); when it names
#     another tree, refresh refuses Step 2.  With no stamp at all the seed refuses
#     before the multi-hour Step 1, since refresh certainly would after it.
# Remedies for a prior build: run the merge gate in <merge-verify> (command: see
# --help, Prerequisites), which re-stamps it; or, for a genuinely cold seed,
# remove <merge-verify>/target.  A cold seed refused for a stale pin takes the
# remedy refresh names.  Blocks H, I, J and L of
# tests/infra/test_seed_warm_base_initial.sh are the executable spec.
#
# Options:
#   --mount DIR         Warm-lane mount point
#                       (env: REIFY_WARM_LANE_MOUNT; default: <_default_mount>)
#   --base-dir DIR      Base directory to seed
#                       (default: <mount>/base/target)
#   --merge-verify DIR  _merge-verify worktree to cold-build
#                       (default: <mount>/worktrees/_merge-verify)
#   --build-cmd CMD     Cold-build command run inside <merge-verify> through
#                       scripts/canon_run.py exec, so the base is built under the
#                       host's cache policy (PRD decision 9)
#                       (env: REIFY_SEED_BUILD_CMD; default: cargo build --release)
#   --landed-commit SHA Assert advancing HEAD == SHA AND that SHA has landed (is an
#                       ancestor of refs/heads/main) (passed to refresh-warm-base.sh
#                       inv.9 provenance guard; default: HEAD of the --merge-verify
#                       worktree (git -C <merge-verify> rev-parse HEAD)).  It binds
#                       refresh's anti-WIP checks only: the gen is stamped with the
#                       built-at commit refresh resolves from dark-factory's on-disk
#                       pin, else SHA
#   --rustflags VALUE   RUSTFLAGS stamp for the base (default: ${RUSTFLAGS:-})
#   --invocation FP     Invocation fingerprint stamp (default: '')
#   -h, --help          Print this message and exit.
#
# Stdout:  empty — all diagnostics on stderr (matches refresh-warm-base.sh +
#          warm-lane-preflight.sh convention; exit code is the signal).
# Stderr:  all progress messages and errors.
#
# Prerequisites:
#   - provision-warm-lane-fs.sh (R2): XFS mount at <mount> with reflink support.
#   - relocate-worktrees-to-warm-lane.sh (R3): worktrees on XFS.
#   - _merge-verify worktree must be a clean git worktree (no uncommitted tracked
#     changes) at a commit already on refs/heads/main.

set -euo pipefail

# ── log helpers (all write to stderr) ─────────────────────────────────────────
info()  { printf '\033[1;34m[info]\033[0m  %s\n' "$*" >&2; }
ok()    { printf '\033[1;32m[ok]\033[0m    %s\n' "$*" >&2; }
warn()  { printf '\033[1;33m[warn]\033[0m  %s\n' "$*" >&2; }
err()   { printf '\033[1;31m[error]\033[0m %s\n' "$*" >&2; }

# ── locate script dir + repo root ─────────────────────────────────────────────
_SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$_SCRIPT_DIR/.." && pwd)"

# ── default mount dir: ascend past worktrees/ if present ──────────────────────
# Mirrors provision-warm-lane-fs.sh + relocate-worktrees-to-warm-lane.sh so all
# warm-lane scripts agree on the default mount path.
_default_mount() {
    local repo="${1:-$REPO_ROOT}"
    local parent
    parent="$(dirname "$repo")"
    # If the repo root is inside a worktrees/ directory, surface one level higher
    # so the warm-lanes dir lives beside the worktrees tree, not inside a worktree.
    if [ "$(basename "$parent")" = "worktrees" ]; then
        parent="$(dirname "$parent")"
    fi
    echo "$parent/warm-lanes"
}

# ── usage ──────────────────────────────────────────────────────────────────────
_usage() {
    cat >&2 <<EOF
Usage: $(basename "$0") [OPTIONS]

  One-shot operator script: seed the warm-lane base at <mount>/base/target
  and validate it with the preflight checker (R4 activation step).

  Run once per host after provision-warm-lane-fs.sh (R2) and
  relocate-worktrees-to-warm-lane.sh (R3) in the #4665 deploy window.

  3-step choreography:
    1. Cold-build <merge-verify>/target/ (cargo build --release or --build-cmd).
    2. refresh-warm-base.sh --landed-commit <HEAD> ... to initialize the gen-dir base.
    3. warm-lane-preflight.sh --mount <mount> ... to validate all 5 checks pass.
  The script's exit status is the preflight result.

  Options:
    --mount DIR         Warm-lane mount point
                        (env: REIFY_WARM_LANE_MOUNT; default: $(_default_mount))
    --base-dir DIR      Base dir to seed (default: <mount>/base/target)
    --merge-verify DIR  _merge-verify worktree (default: <mount>/worktrees/_merge-verify)
    --build-cmd CMD     Build command run inside <merge-verify> through
                        scripts/canon_run.py exec, so the base is built under the
                        host's cache policy (canonical-build-path PRD decision 9)
                        (env: REIFY_SEED_BUILD_CMD; default: cargo build --release)
    --landed-commit SHA Assert advancing HEAD == SHA AND that SHA has landed
                        (is an ancestor of refs/heads/main)
                        (default: HEAD of the --merge-verify worktree:
                         git -C <merge-verify> rev-parse HEAD). It binds refresh's
                        anti-WIP checks only: the gen is stamped with the built-at
                        commit refresh-warm-base.sh resolves from dark-factory's
                        on-disk pin, else SHA
    --rustflags VALUE   RUSTFLAGS stamp (default: \${RUSTFLAGS:-})
    --invocation FP     Invocation fingerprint stamp (default: '')
    -h, --help          Print this message and exit.

  Stdout:  empty (exit code is the signal).
  Stderr:  all diagnostics.

  Prerequisites:
    - XFS mount at <mount> with reflink support (provision-warm-lane-fs.sh)
    - _merge-verify worktree on XFS (relocate-worktrees-to-warm-lane.sh)
    - _merge-verify must be a clean git worktree at a commit already on refs/heads/main
    - <merge-verify>/target is absent or empty (a cold seed, whose build the seed
      stamps with HEAD's tree when the build writes no reify-verify-attempt.json,
      refused before the build when refresh-warm-base.sh --check-build-tree
      rejects HEAD's tree, as it does against a stale built-at pin),
      or it carries a reify-verify-attempt.json naming the built-at commit's tree
      (see --landed-commit), because Step 2 refuses an unstamped build or one
      stamped for another tree: remove <merge-verify>/target for a cold seed, or
      re-stamp it with the merge gate
      (DF_VERIFY_ROLE=merge scripts/verify.sh all --profile both --scope all)
EOF
}

# ── arg parsing ────────────────────────────────────────────────────────────────
MOUNT="${REIFY_WARM_LANE_MOUNT:-}"
BASE_DIR=""
MERGE_VERIFY=""
BUILD_CMD="${REIFY_SEED_BUILD_CMD:-}"
LANDED_COMMIT=""
RUSTFLAGS_VAL="${RUSTFLAGS:-}"
INVOCATION_VAL=""

while [ $# -gt 0 ]; do
    case "$1" in
        -h|--help)
            _usage; exit 0 ;;
        --mount)
            [ $# -ge 2 ] || { err "--mount requires a value"; exit 2; }
            MOUNT="$2"; shift 2 ;;
        --base-dir)
            [ $# -ge 2 ] || { err "--base-dir requires a value"; exit 2; }
            BASE_DIR="$2"; shift 2 ;;
        --merge-verify)
            [ $# -ge 2 ] || { err "--merge-verify requires a value"; exit 2; }
            MERGE_VERIFY="$2"; shift 2 ;;
        --build-cmd)
            [ $# -ge 2 ] || { err "--build-cmd requires a value"; exit 2; }
            BUILD_CMD="$2"; shift 2 ;;
        --landed-commit)
            [ $# -ge 2 ] || { err "--landed-commit requires a value"; exit 2; }
            LANDED_COMMIT="$2"; shift 2 ;;
        --rustflags)
            [ $# -ge 2 ] || { err "--rustflags requires a value"; exit 2; }
            RUSTFLAGS_VAL="$2"; shift 2 ;;
        --invocation)
            [ $# -ge 2 ] || { err "--invocation requires a value"; exit 2; }
            INVOCATION_VAL="$2"; shift 2 ;;
        *)
            err "Unknown flag: $1"
            err "Run '$(basename "$0") --help' for usage."
            exit 2 ;;
    esac
done

# ── resolve defaults ───────────────────────────────────────────────────────────
if [ -z "$MOUNT" ]; then
    MOUNT="$(_default_mount)"
fi
if [ -z "$BASE_DIR" ]; then
    BASE_DIR="$MOUNT/base/target"
fi
if [ -z "$MERGE_VERIFY" ]; then
    MERGE_VERIFY="$MOUNT/worktrees/_merge-verify"
fi
if [ -z "$BUILD_CMD" ]; then
    BUILD_CMD="cargo build --release"
fi

# ── export effective RUSTFLAGS once for all downstream consumers ───────────────
# Three consumers must agree on one effective RUSTFLAGS value:
#   1. The cold build (bash -c "$BUILD_CMD") — compiles the base.
#   2. refresh-warm-base.sh --rustflags arg — stamps <base>.rustflags.
#   3. warm-lane-preflight.sh Check 5 — compares the stamp against its OWN
#      process ${RUSTFLAGS:-} (it has no --rustflags flag).
# Without this export, when --rustflags differs from the ambient env, the build
# inherits the ambient value (false provenance) and preflight's Check 5 reads
# ambient != stamp → non-zero even on a correctly seeded base (inv.9 / D4).
# A single export here makes the build, stamp, and preflight all observe the
# operator-specified value; it is a no-op on the default path (--rustflags ""
# with unset ambient → RUSTFLAGS="").
export RUSTFLAGS="$RUSTFLAGS_VAL"

info "seed-warm-base-initial.sh: mount=$MOUNT  base=$BASE_DIR  merge-verify=$MERGE_VERIFY  RUSTFLAGS=${RUSTFLAGS:-<empty>}"

# ── Step 0: validate _merge-verify worktree (fail-closed, before building) ───
if [ ! -d "$MERGE_VERIFY" ]; then
    err "The _merge-verify worktree directory does not exist: $MERGE_VERIFY"
    err "Expected path: $MERGE_VERIFY"
    err "Run provision-warm-lane-fs.sh (R2) and relocate-worktrees-to-warm-lane.sh (R3)"
    err "first, then ensure the orchestrator has provisioned the _merge-verify worktree."
    exit 1
fi
if ! git -C "$MERGE_VERIFY" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    err "The _merge-verify directory exists but is NOT inside a git worktree: $MERGE_VERIFY"
    err "Expected path: $MERGE_VERIFY"
    err "Ensure the _merge-verify worktree is provisioned and initialized."
    exit 1
fi
info "Merge-verify worktree validated: $MERGE_VERIFY"

# ── Step 0b: cheap early FS pre-checks (fail fast before the cold build) ──────
# Mirror warm-lane-preflight.sh Checks 1–2 here so a misconfigured mount
# (R2 skipped or failed) aborts in seconds rather than after the multi-hour build.
info "Pre-check: verifying mount and reflink capability at $MOUNT ..."
if ! mountpoint -q "$MOUNT"; then
    err "Pre-check: $MOUNT is not a mounted filesystem."
    err "Run provision-warm-lane-fs.sh (R2) to mount the XFS loopback before seeding."
    exit 1
fi
_probe_dir="$MOUNT/.seed-probe-$$"
mkdir -p "$_probe_dir"
printf 'probe' > "$_probe_dir/src"
if ! cp --reflink=always "$_probe_dir/src" "$_probe_dir/dst" 2>/dev/null; then
    rm -rf "$_probe_dir" 2>/dev/null || true
    err "Pre-check: $MOUNT does not support reflinks (cp --reflink=always probe failed)."
    err "Ensure <mount> is an XFS filesystem with reflink=1 (provision-warm-lane-fs.sh R2)."
    exit 1
fi
rm -rf "$_probe_dir" 2>/dev/null || true
ok "Pre-check: mount and reflink OK."

# ── Step 0c: cold seed, or a prior build that carries its build stamp ─────────
# Header "Build stamp": an absent or empty target/ is a cold seed whose build this
# script stamps after Step 1; a cold seed whose HEAD tree refresh would refuse,
# and a prior build with no stamp, are refused here, before the multi-hour
# build, as refresh would refuse them after.
_SIDECAR="$MERGE_VERIFY/target/reify-verify-attempt.json"
_COLD_SEED=0
_COLD_TREE=""
if [ -z "$(ls -A "$MERGE_VERIFY/target" 2>/dev/null)" ]; then
    _COLD_SEED=1
    if ! _COLD_TREE="$(git -C "$MERGE_VERIFY" rev-parse --verify --quiet HEAD:)"; then
        err "Cold seed: HEAD of the _merge-verify worktree does not resolve to a tree: $MERGE_VERIFY"
        exit 1
    fi
    info "Cold seed: $MERGE_VERIFY/target is absent or empty; Step 1 builds tree $_COLD_TREE."
    # Step 2's anti-WIP check passes only for --landed-commit == HEAD, so the
    # question is asked at HEAD.
    if ! "$_SCRIPT_DIR/refresh-warm-base.sh" --check-build-tree "$_COLD_TREE" \
            --landed-commit "$(git -C "$MERGE_VERIFY" rev-parse HEAD)" "$MERGE_VERIFY/target"; then
        err "Cold seed refused before the cold build: Step 2's refresh-warm-base.sh would refuse"
        err "the tree Step 1 builds ($_COLD_TREE), for the reason it gives above."
        exit 1
    fi
elif [ ! -e "$_SIDECAR" ]; then
    err "$MERGE_VERIFY/target holds a prior build but no build-provenance sidecar: $_SIDECAR"
    err "Step 2's refresh-warm-base.sh refuses a target with no sidecar (inv.9), so the base"
    err "cannot be seeded from this build; refusing before the cold build."
    err "For a genuinely cold seed (no merge verify in flight), remove it and re-run this script:"
    err "    rm -rf \"$MERGE_VERIFY/target\""
    err "or re-stamp it by running the merge gate in $MERGE_VERIFY:"
    err "    DF_VERIFY_ROLE=merge scripts/verify.sh all --profile both --scope all"
    exit 1
fi

# ── Step 1: cold-build the _merge-verify target/ ──────────────────────────────
info "Step 1: cold-building _merge-verify target/ (cmd: $BUILD_CMD; RUSTFLAGS=${RUSTFLAGS:-<empty>}) ..."
if ! (cd "$MERGE_VERIFY" && "$_SCRIPT_DIR/canon_run.py" exec -- bash -c "$BUILD_CMD"); then
    err "Cold build of _merge-verify failed (cmd: $BUILD_CMD); base NOT seeded."
    err "Fix the build failure and re-run this script."
    exit 1
fi
ok "Cold build complete."

# Assert target/ is non-empty before proceeding to refresh — fail-closed:
# a failed or no-op build must never seed the base.
if [ ! -d "$MERGE_VERIFY/target" ] || [ -z "$(ls -A "$MERGE_VERIFY/target" 2>/dev/null)" ]; then
    err "Cold build completed but <merge-verify>/target is missing or empty: $MERGE_VERIFY/target"
    err "A no-op build must not seed the base (fail-closed)."
    err "Check the build command: $BUILD_CMD"
    exit 1
fi
ok "target/ non-empty — advancing source ready."

# Stamp a cold build (Step 0c) unless the build stamped itself. After the
# non-empty assertion, so the stamp can never make an empty build look built.
if [ "$_COLD_SEED" = "1" ] && [ ! -e "$_SIDECAR" ]; then
    printf '{"tree_oid":"%s","profiles":"","timestamp":"%s"}\n' \
        "$_COLD_TREE" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$_SIDECAR"
    ok "Stamped the cold build as built from tree $_COLD_TREE: $_SIDECAR"
fi

# ── Step 2: initialize the gen-dir base via refresh-warm-base.sh ──────────────
# Ensure <mount>/base (parent of base-dir) exists so refresh can resolve it.
mkdir -p "$(dirname "$BASE_DIR")"

# Resolve landed commit: --landed-commit flag takes precedence; else use worktree HEAD.
# It feeds refresh's anti-WIP checks; refresh resolves the built-at commit it
# stamps the gen with (dark-factory's on-disk pin, else this commit).
if [ -z "$LANDED_COMMIT" ]; then
    LANDED_COMMIT="$(git -C "$MERGE_VERIFY" rev-parse HEAD)"
fi

info "Step 2: initializing gen-dir base via refresh-warm-base.sh ..."
info "  advancing source: $MERGE_VERIFY/target"
info "  base dir:         $BASE_DIR"
info "  landed-commit:    $LANDED_COMMIT"
_refresh_rc=0
"$_SCRIPT_DIR/refresh-warm-base.sh" \
    --landed-commit "$LANDED_COMMIT" \
    --rustflags "$RUSTFLAGS_VAL" \
    --invocation "$INVOCATION_VAL" \
    "$MERGE_VERIFY/target" \
    "$BASE_DIR" || _refresh_rc=$?
if [ "$_refresh_rc" -ne 0 ]; then
    err "Step 2 refused: refresh-warm-base.sh exited $_refresh_rc."
    err "See its message above for the state of the base."
    # The remedy deletes target/, which can cure a refusal only when target/ held a
    # prior build before Step 1 (Step 0c); this script's own cold build is never
    # offered for deletion. The tree comparison stays in refresh.
    if [ "$_COLD_SEED" = "0" ]; then
        err "If the refusal above is a built-tree mismatch, $MERGE_VERIFY/target still holds a"
        err "prior merge verify's stamped build: Step 1's build does not replace that stamp or"
        err "the debug artifacts it describes."
        err "For a genuinely cold seed (no merge verify in flight), remove it and re-run this script:"
        err "    rm -rf \"$MERGE_VERIFY/target\""
        err "or rebuild it at the landed commit with the merge gate, as the refusal says."
    fi
    exit "$_refresh_rc"
fi

# ── Step 3: validate with warm-lane-preflight.sh ──────────────────────────────
# The script's overall exit status gates on the preflight result.
# Only report success when the REAL preflight passes all 5 checks.
info "Step 3: validating base with warm-lane-preflight.sh ..."
if ! "$_SCRIPT_DIR/warm-lane-preflight.sh" \
        --mount "$MOUNT" \
        --base-dir "$BASE_DIR" \
        --invocation "$INVOCATION_VAL"; then
    err "Preflight validation FAILED — base at $BASE_DIR did NOT pass all checks."
    err "The base was seeded but is not ready for use."
    err "Re-run this script after resolving the preflight failure."
    exit 1
fi

ok "seed-warm-base-initial: base seeded and validated at $BASE_DIR — all checks passed."
