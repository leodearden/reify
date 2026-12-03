#!/usr/bin/env bash
# scripts/refresh-warm-base.sh — Atomically refresh the warm-lane CoW pool base
# from an advancing target directory using XFS reflinks.
#
# Usage:
#   scripts/refresh-warm-base.sh <advancing_target_dir> <base_dir> [OPTIONS]
#   scripts/refresh-warm-base.sh --check-frag <base_dir> [--frag-threshold N]
#   scripts/refresh-warm-base.sh --check-build-tree TREE --landed-commit SHA <advancing_target_dir>
#
# Positional (normal mode):
#   <advancing_target_dir>   Source dir to reflink-copy from (e.g. Cargo target/).
#   <base_dir>               Destination base dir (e.g. /warm-lanes/base/target).
#
# Options:
#   --landed-commit SHA      (Required for normal refresh) Assert that the
#                            advancing target's git worktree HEAD == SHA AND
#                            that SHA is an ancestor of refs/heads/main.
#                            Provenance guard (inv.9): refuses WIP lanes
#                            (uncommitted tracked changes), mismatched HEADs
#                            and unlanded commits, and a target with no
#                            reify-verify-attempt.json or whose tree_oid is
#                            not the built-at commit's tree. The built-at
#                            commit is the one
#                            refs/dark-factory/warm-base/merge-verify-built-at
#                            names when it resolves to a commit, else SHA;
#                            the gen is stamped with it. Not used by
#                            --check-frag.
#   --check-frag             Read-only defrag check: print verdict token (ok |
#                            reseed-due) + max per-file extent count to stdout;
#                            performs NO refresh. Stdout token contract: "ok N" or
#                            "reseed-due N" where N is the max extent count seen.
#                            exit 0 on a successful check; non-zero on hard errors
#                            (xfs_bmap missing, base_dir missing).
#   --frag-threshold N       Extent threshold for --check-frag (default: 64).
#   --check-build-tree TREE  Read-only: exit 0 when a target built from TREE (a
#                            full tree OID) would pass item 1's built-tree check
#                            at --landed-commit SHA, i.e. TREE is the built-at
#                            commit's tree; else exit 1 with the refusal and its
#                            remedy. Runs no anti-WIP check, performs NO
#                            refresh, and <advancing_target_dir> need not exist
#                            (only its parent worktree is read). For a caller
#                            about to build TREE, e.g. a cold seed.
#   --rustflags VALUE        RUSTFLAGS stamp to write after swap (default: ${RUSTFLAGS:-}).
#   --invocation FP          Invocation fingerprint stamp to write after swap (default: '').
#   -h, --help               Print this message and exit.
#
# Stdout:  empty on the refresh path; "ok N" or "reseed-due N" on --check-frag.
#          All other output goes to stderr.
# Stderr:  all progress messages and errors.
#
# Refresh mechanics:
#   1. Provenance guard (inv.9): refuse if advancing worktree is dirty (uncommitted
#      tracked changes), --landed-commit <sha> is absent / mismatched vs HEAD,
#      or <sha> is not an ancestor of refs/heads/main, or the advancing target's
#      reify-verify-attempt.json is missing or records a built tree other than
#      the built-at commit's tree (compared by tree, not commit). The built-at
#      commit X is the commit refs/dark-factory/warm-base/merge-verify-built-at
#      names when it resolves to one (dark-factory writes it once _merge-verify's
#      own verify passed; on a rebased landing X is the pre-rebase candidate, not
#      on main), else <sha>. The anti-WIP checks bind <sha> alone. A pin that
#      exists but names no commit is not used, and is reported as such.
#      Fail-closed: no swap on refusal. A refusal against a pin names deleting
#      the pin as its remedy, since a rebuild stamps <sha>'s tree, not X's.
#   2. Symlink-gen staging: build <base_dir>.gen.<N>.partial via
#      cp -a --reflink=always (fail-closed — P2), rename to <base_dir>.gen.<N>.
#   2a.Drop canonical-build-path invocation files from the staging copy, never
#      from the advancing target: the invocation journal of any build
#      directory and the private sccache server's pid-named session files,
#      sockets included. One call to the sibling
#      scripts/drop-canon-invocation-files.py on <base_dir>.gen.<N>.partial. A
#      failure, or a missing sibling, aborts the refresh before the
#      partial→gen rename. Rule: that script's header and PRD §9.5 inv.17.
#      Executable spec: tests/infra/test_drop_canon_invocation_files.py RefreshStep.
#   2b.Prune unconsulted units from the staging copy: one call to the sibling
#      scripts/prune-unconsulted-target.sh --prune-dead-unit-records on
#      <base_dir>.gen.<N>.partial/debug (debug only, 7-day window, atime probed
#      on the advancing dir). A dead compile unit loses its deps files, its
#      depth-1 .dwo shards and its .fingerprint record; a unit with a build/
#      dir keeps its record and shards. A failure at any stage, or a missing
#      sibling, aborts the refresh before the partial→gen rename. Rule, skips
#      and exit codes: that script's header. Its victim_bytes is apparent
#      here: reflinked extents stay shared with the advancing source until
#      that drops them too.
#      Executable spec: tests/infra/test_refresh_warm_base.sh Block LIVE.
#   2c.Evict build-script runs the advancing worktree's cargo would rerun: one
#      call to the sibling scripts/evict-dirty-target-units.py --build-root
#      <advancing worktree> on <base_dir>.gen.<N>.partial, which deletes each
#      such run's `output` freshness reference from the staging copy only. A
#      failure, or a missing sibling, aborts the refresh before the
#      partial→gen rename. Rule: that script's header and PRD §9.5 inv.14.
#      Executable spec: tests/infra/test_evict_dirty_target_units.py RefreshStep.
#   2d.Evict tree-sitter-reify runs a seeded lane's verify preflight would force
#      on: one call to the sibling scripts/tree-sitter-freshness.sh evict-stale
#      --build-root <advancing worktree> on <base_dir>.gen.<N>.partial, which
#      deletes from the staging copy only each tree-sitter-reify build-script RUN
#      dir whose out/tree_sitter_inputs.stamp does not match the promoted tree's
#      --print-fingerprint, with its .fingerprint record. Kept, such a dormant
#      dir makes every seeded lane's `ensure` force a rebuild, since the seed
#      rewinds the ledger's mtime witness. A failure, or a missing sibling,
#      aborts the refresh before the partial→gen rename. Rule: that script's
#      header and PRD §9.5 inv.16.
#      Executable spec: tests/infra/test_tree_sitter_stale_run_eviction.py RefreshStep.
#   3. Bootstrap (first refresh): if <base_dir> is a pre-existing real dir,
#      rename it to a retired gen dir first (never rename-over-populated).
#   4. Write per-gen authoritative built-at stamp: <base_dir>.gen.<N>.basecommit
#      = the built-at commit X of item 1 (--landed-commit when no pin resolves),
#      whose tree the guard matched against the sidecar.  X need not be on main:
#      the seed only diffs it against a lane's working tree.  Written AFTER the
#      partial→gen rename and BEFORE the atomic symlink swap so the stamp is present
#      the instant the symlink flips.  PER-GEN (sibling of the gen dir, NOT a single
#      shared file) so any clone pinning gen.N via `flock -s` reads gen.N's OWN
#      immutable commit — TOCTOU-free under concurrent refreshes (inv.8).
#      Consumed by seed-warm-lane.sh as the authoritative delta-touch base (priority
#      over the drift-prone legacy .warm-base-meta BASE_COMMIT, esc-3468-75).
#   4b.Write per-gen build-worktree stamp: <base_dir>.gen.<N>.buildroot = realpath of
#      the advancing worktree ROOT (dirname(advancing_target_dir), the same _prov_wt
#      resolved by the inv.9 provenance guard).  Written alongside .basecommit (same
#      timing/TOCTOU properties).  Consumed by seed-warm-lane.sh to detect when the
#      base's test binaries baked a CARGO_MANIFEST_DIR (or other env!() path macro)
#      pointing at a build worktree that differs from the consuming lane, so it can
#      relink the affected test binaries (task 4983, esc-4906-57).
#      The gen's reader lock <base_dir>.gen.<N>.lock (item 6) is created here
#      too, with the same timing: it exists the instant the symlink flips, so a
#      reader opens the EXISTING lock and never creates it.
#   4c.Pin the built-at stamp: the ref refs/reify/warm-base/<base-key>/<N> names
#      the .basecommit commit, so the object outlives the _merge-verify reflog and
#      dark-factory's own pin, both of which a reset drops (a seed's delta-touch
#      diff against a vanished stamp fails closed).  <base-key> is the git
#      hash-object of the canonical base path (realpath of <base_dir>'s parent,
#      plus its basename), so two bases in one repository never share a pin.
#      Written with .basecommit, before the swap; a failed write aborts the refresh.
#   5. Atomic whole-tree swap: ln -sfn <base_dir>.gen.<N> <base_dir>
#      (ln -sfn is atomic on Linux: symlink + rename under the hood).
#   6. Reader-refcount GC: sweep every retired gen N, found through its
#      <base_dir>.gen.<N> dir OR any of its sidecars (GEN_SIDECARS), so a gen
#      whose dir is already gone (an interrupted reap, a reader that re-created
#      the lock) stays visible to every later sweep.
#      Each is reaped by one mechanism: rm -rf the gen dir (a no-op when it is
#      gone) while holding its per-gen flock -n -x <gen>.lock ACROSS the rm so no
#      reader can sneak in mid-deletion; then remove the gen's pin ref (item 4c),
#      its stamps, and its .lock last, so an interrupted reap always leaves a
#      file the next sweep finds. A reap that fails for any reason but a held
#      lock is warned about, never logged as a reader. A consuming clone MUST hold
#      flock -s <base_dir>.gen.<N>.lock for the duration of its cp -a walk of
#      that gen — the flock defers the reap until the clone finishes — and opens
#      the EXISTING lock (item 4b) without creating it. (Separates dir-entry
#      refcount from XFS extent-refcount, which are orthogonal.) A gen kept for a
#      reader keeps its sidecars and its pin.
#   7. Write self-description stamps: <base_dir>.rustflags, <base_dir>.invocation
#
# In-flight clone independence (B6 + D10): the atomic symlink swap means readers
# that have already resolved the symlink to a concrete gen dir remain coherent for
# that gen. The reader-refcount flock defers dir-entry removal until the clone walk
# completes — an rm while a reader holds flock -s would ENOENT the clone mid-walk.
#
# Sidecar stamp convention: <base_dir>.rustflags, <base_dir>.invocation, and
# per-gen <base_dir>.gen.<N>.basecommit / .buildroot / .lock are adjacent to the
# base dir (sibling files, NOT inside the dir). warm-lane-preflight.sh reads
# .rustflags/.invocation; seed-warm-lane.sh reads .basecommit (authoritative) and
# the legacy .warm-base-meta for delta-touch provenance, and .buildroot to detect a
# build-worktree mismatch for the env!()-baked-path test relink (task 4983); a
# consuming clone holds .lock shared (item 6).

set -euo pipefail

_SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# ── log helpers (all write to stderr) ─────────────────────────────────────────
info()  { printf '\033[1;34m[info]\033[0m  %s\n' "$*" >&2; }
ok()    { printf '\033[1;32m[ok]\033[0m    %s\n' "$*" >&2; }
warn()  { printf '\033[1;33m[warn]\033[0m  %s\n' "$*" >&2; }
err()   { printf '\033[1;31m[error]\033[0m %s\n' "$*" >&2; }

# ── usage ──────────────────────────────────────────────────────────────────────
_usage() {
    cat >&2 <<EOF
Usage: $(basename "$0") <advancing_target_dir> <base_dir> [OPTIONS]
       $(basename "$0") --check-frag <base_dir> [--frag-threshold N]
       $(basename "$0") --check-build-tree TREE --landed-commit SHA <advancing_target_dir>

  Atomically refresh the warm-lane CoW pool base from an advancing target
  directory using XFS reflinks (cp --reflink=always, never auto).

  Positional (normal mode):
    <advancing_target_dir>   Source directory to copy from (e.g. Cargo target/).
    <base_dir>               Destination base directory (e.g. /warm-lanes/base/target).

  Options:
    --landed-commit SHA      (Required for refresh) Assert advancing worktree
                             HEAD == SHA and that SHA has landed (is an ancestor
                             of ${LANDED_REF}); refuses WIP lanes (uncommitted
                             tracked changes), head mismatches, unlanded
                             commits, and a target with no
                             reify-verify-attempt.json or whose tree_oid is
                             not the built-at commit's tree (that of
                             ${BUILT_AT_PIN_REF}
                             when it names a commit, else SHA). Not used by
                             --check-frag.
    --check-frag             Read-only: print "ok N" or "reseed-due N" (extent count).
    --frag-threshold N       Extent threshold for --check-frag (default: 64).
    --check-build-tree TREE  Read-only: exit 0 when a target built from TREE would
                             pass the built-tree check at --landed-commit SHA, else
                             1 with the refusal. No anti-WIP check, no refresh.
    --rustflags VALUE        RUSTFLAGS stamp written after swap (default: \${RUSTFLAGS:-}).
    --invocation FP          Invocation fingerprint stamp written after swap (default: '').
    -h, --help               Print this message and exit.

  Stdout:  empty (refresh path) or "ok N" / "reseed-due N" (--check-frag).
  Stderr:  all diagnostics.
EOF
}

# ── arg parsing ────────────────────────────────────────────────────────────────
ADVANCING_DIR=""
BASE_DIR=""
CHECK_FRAG=0
CHECK_BUILD_TREE=""
FRAG_THRESHOLD=64
RUSTFLAGS_VAL="${RUSTFLAGS:-}"
INVOCATION_VAL=""
LANDED_COMMIT=""
readonly LANDED_REF="refs/heads/main"
# dark_factory 6696's contract: the commit _merge-verify's target was built and
# verified at, which on a rebased landing is not --landed-commit.
readonly BUILT_AT_PIN_REF="refs/dark-factory/warm-base/merge-verify-built-at"

while [ $# -gt 0 ]; do
    case "$1" in
        -h|--help)
            _usage; exit 0 ;;
        --check-frag)
            CHECK_FRAG=1; shift ;;
        --frag-threshold)
            [ $# -ge 2 ] || { err "--frag-threshold requires a value"; exit 2; }
            FRAG_THRESHOLD="$2"; shift 2 ;;
        --check-build-tree)
            [ $# -ge 2 ] || { err "--check-build-tree requires a value"; exit 2; }
            CHECK_BUILD_TREE="$2"; shift 2 ;;
        --rustflags)
            [ $# -ge 2 ] || { err "--rustflags requires a value"; exit 2; }
            RUSTFLAGS_VAL="$2"; shift 2 ;;
        --invocation)
            [ $# -ge 2 ] || { err "--invocation requires a value"; exit 2; }
            INVOCATION_VAL="$2"; shift 2 ;;
        --landed-commit)
            [ $# -ge 2 ] || { err "--landed-commit requires a value"; exit 2; }
            LANDED_COMMIT="$2"; shift 2 ;;
        -*)
            err "Unknown flag: $1"
            err "Run '$(basename "$0") --help' for usage."
            exit 2 ;;
        *)
            if [ -z "$ADVANCING_DIR" ]; then
                ADVANCING_DIR="$1"
            elif [ -z "$BASE_DIR" ]; then
                BASE_DIR="$1"
            else
                err "Unexpected positional argument: $1"
                err "Run '$(basename "$0") --help' for usage."
                exit 2
            fi
            shift ;;
    esac
done

# ── --check-frag mode: needs only <base_dir> ──────────────────────────────────
if [ "$CHECK_FRAG" = "1" ]; then
    # Accept either "script --check-frag <base_dir>" (one positional, ends in
    # ADVANCING_DIR slot) or with the second positional (BASE_DIR slot).
    if [ -n "$ADVANCING_DIR" ] && [ -z "$BASE_DIR" ]; then
        BASE_DIR="$ADVANCING_DIR"
        ADVANCING_DIR=""
    fi
    if [ -z "$BASE_DIR" ]; then
        err "Missing required argument: <base_dir>"
        err "Run '$(basename "$0") --help' for usage."
        exit 2
    fi
    if [ ! -d "$BASE_DIR" ]; then
        err "--check-frag: base_dir not found or not a directory: $BASE_DIR"
        exit 1
    fi
    # Count extents per regular file; track max.
    # xfs_bmap failure (not on PATH, not an XFS file, etc.) exits non-zero with
    # an actionable message — no silent swallowing (do NOT use || true here).
    max_extents=0
    while IFS= read -r -d '' f; do
        _bmap_out=""
        if ! _bmap_out=$(xfs_bmap "$f" 2>&1); then
            err "--check-frag: xfs_bmap failed on $f"
            err "$_bmap_out"
            err "Is xfsprogs installed? Is $BASE_DIR on an XFS filesystem?"
            err "Install xfsprogs or run on an XFS volume."
            exit 1
        fi
        n=$(printf '%s\n' "$_bmap_out" | grep -c '^\s*[0-9]*:' || true)
        [ "$n" -gt "$max_extents" ] && max_extents=$n
    done < <(find "$BASE_DIR" -type f -print0 2>/dev/null)
    if [ "$max_extents" -ge "$FRAG_THRESHOLD" ]; then
        printf 'reseed-due %d\n' "$max_extents"
    else
        printf 'ok %d\n' "$max_extents"
    fi
    exit 0
fi

# ── The built-at commit and the built-tree check (header item 1) ──────────────
# The sidecar's writer and schema home is scripts/verify.sh (add_test_passes'
# attempt-0 stamp); the extractor in _assert_built_tree_is_built_at_tree is that
# file's own reader. seed-warm-base-initial.sh also writes it, for a cold build
# it made itself.
readonly MERGE_GATE_RESTAMP_CMD="DF_VERIFY_ROLE=merge scripts/verify.sh all --profile both --scope all"

# _resolve_built_at <worktree> <landed>: sets the readonly BUILT_AT (the pin's
# commit when the pin names one, else <landed>), BUILT_AT_PIN (the pin's state:
# commit, absent, or not-a-commit) and BUILT_AT_TREE; refuses when BUILT_AT
# names no tree. The unpeeled lookup tells a broken pin from a missing one.
_resolve_built_at() {
    local wt="$1" landed="$2" pinned
    pinned="$(git -C "$wt" rev-parse --verify --quiet "${BUILT_AT_PIN_REF}^{commit}" 2>/dev/null || true)"
    if [ -n "$pinned" ]; then
        readonly BUILT_AT="$pinned" BUILT_AT_PIN="commit"
    elif git -C "$wt" rev-parse --verify --quiet "$BUILT_AT_PIN_REF" >/dev/null 2>&1; then
        readonly BUILT_AT="$landed" BUILT_AT_PIN="not-a-commit"
    else
        readonly BUILT_AT="$landed" BUILT_AT_PIN="absent"
    fi
    BUILT_AT_TREE="$(git -C "$wt" rev-parse --verify --quiet "${BUILT_AT}^{tree}" 2>/dev/null || true)"
    readonly BUILT_AT_TREE
    if [ -z "$BUILT_AT_TREE" ]; then
        err "Provenance guard: the built-at commit does not resolve to a tree: $BUILT_AT ($(_built_at_label))"
        err "  Worktree: $wt"
        err "The tree the advancing target was built from cannot be checked. Refusing (fail-closed)."
        exit 1
    fi
}

_built_at_label() {
    case "$BUILT_AT_PIN" in
        commit)       printf 'from %s' "$BUILT_AT_PIN_REF" ;;
        not-a-commit) printf '= --landed-commit: %s exists but names no commit' "$BUILT_AT_PIN_REF" ;;
        absent)       printf '= --landed-commit: no %s' "$BUILT_AT_PIN_REF" ;;
    esac
}

# _err_built_tree_remedy <worktree>: the cure for a built-tree refusal. A rebuild
# stamps the sidecar with --landed-commit's tree, so while the pin names another
# commit a rebuild is refused again; the pin has to go first.
_err_built_tree_remedy() {
    local wt="$1"
    if [ "$BUILT_AT_PIN" = "commit" ]; then
        err "dark-factory keeps $BUILT_AT_PIN_REF only while target/ holds that commit's own"
        err "verified build, so this pin is stale. A rebuild cannot cure this refusal while the pin"
        err "names $BUILT_AT: it stamps the landed commit's tree, which is refused again."
        err "Delete the stale pin, after which the check is made against --landed-commit:"
        err "    git -C \"$wt\" update-ref -d $BUILT_AT_PIN_REF"
        err "then re-run, or leave it to the next merge verify in $wt, which deletes the pin"
        err "when it resets the worktree."
        return 0
    fi
    err "Rebuild the target at the landed commit with the merge gate, which re-stamps the sidecar:"
    err "    $MERGE_GATE_RESTAMP_CMD"
    err "then re-run this refresh."
}

# _err_built_tree_mismatch <worktree> <built_tree>: the facts and remedy of a
# refusal of a build from a tree other than the built-at commit's.
_err_built_tree_mismatch() {
    local wt="$1" built="$2"
    err "  built tree:      ${built:-<none recorded>}"
    err "  built-at tree:   $BUILT_AT_TREE"
    err "  built-at commit: $BUILT_AT ($(_built_at_label))"
    err "  --landed-commit: $LANDED_COMMIT"
    err "  Worktree:        $wt"
    _err_paths_between_trees "$wt" "$built" "$BUILT_AT_TREE"
    _err_built_tree_remedy "$wt"
}

_err_paths_between_trees() {
    local wt="$1" built="$2" built_at_tree="$3" limit=20 path
    local -a paths=()
    if [ -z "$built" ] || ! git -C "$wt" cat-file -e "${built}^{tree}" 2>/dev/null; then
        err "  The built tree is not in this repository, so the differing paths cannot be listed."
        return 0
    fi
    mapfile -t paths < <(git -C "$wt" diff --name-only --no-renames "$built" "$built_at_tree" 2>/dev/null || true)
    err "  Paths that differ between the built and built-at trees (a seed's delta-touch would miss them):"
    for path in "${paths[@]:0:limit}"; do
        err "    $path"
    done
    if [ "${#paths[@]}" -gt "$limit" ]; then
        err "    ... and $(( ${#paths[@]} - limit )) more"
    fi
}

# ── --check-build-tree mode: needs <advancing_target_dir> and --landed-commit ─
if [ -n "$CHECK_BUILD_TREE" ]; then
    if [ -z "$ADVANCING_DIR" ] || [ -z "$LANDED_COMMIT" ]; then
        err "--check-build-tree needs <advancing_target_dir> and --landed-commit <sha>"
        err "Run '$(basename "$0") --help' for usage."
        exit 2
    fi
    _check_wt="$(dirname "$ADVANCING_DIR")"
    if ! git -C "$_check_wt" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
        err "--check-build-tree: <advancing_target_dir> is not inside a git worktree: $ADVANCING_DIR"
        exit 1
    fi
    _resolve_built_at "$_check_wt" "$LANDED_COMMIT"
    if [ "$CHECK_BUILD_TREE" = "$BUILT_AT_TREE" ]; then
        info "Built-tree check: OK (tree $CHECK_BUILD_TREE is that of the built-at commit $BUILT_AT, $(_built_at_label))"
        exit 0
    fi
    err "Provenance guard: a target built from tree $CHECK_BUILD_TREE would be refused (inv.9):"
    err "  it is not the built-at commit's tree."
    _err_built_tree_mismatch "$_check_wt" "$CHECK_BUILD_TREE"
    exit 1
fi

# ── Normal refresh mode: validate positional args ─────────────────────────────
if [ -z "$ADVANCING_DIR" ]; then
    err "Missing required positional argument: <advancing_target_dir>"
    err "Run '$(basename "$0") --help' for usage."
    exit 2
fi
if [ -z "$BASE_DIR" ]; then
    err "Missing required positional argument: <base_dir>"
    err "Run '$(basename "$0") --help' for usage."
    exit 2
fi

# Validate advancing dir
if [ ! -d "$ADVANCING_DIR" ]; then
    err "<advancing_target_dir> not found or not a directory: $ADVANCING_DIR"
    exit 1
fi
# Validate base parent dir exists (we'll create base_dir itself via cp)
_base_parent="$(dirname "$BASE_DIR")"
if [ ! -d "$_base_parent" ]; then
    err "Parent of <base_dir> does not exist: $_base_parent"
    exit 1
fi
# Resolve BASE_DIR to an absolute path so symlink targets are always absolute.
# A relative BASE_DIR with a directory component (e.g. foo/bar) would produce a
# symlink target foo/bar.gen.N that the kernel resolves relative to bar's PARENT
# directory — yielding foo/foo/bar.gen.N (wrong). Using absolute paths avoids this.
# NB: the parent dir was just verified to exist, so 'cd <parent> && pwd' is safe.
BASE_DIR="$(cd "$(dirname "$BASE_DIR")" && pwd)/$(basename "$BASE_DIR")"

# Header item 4c: the per-gen pin refs of this base live under one key, the hash
# of its canonical path. Not realpath of BASE_DIR itself, which is the gen symlink.
readonly GEN_PIN_REF_ROOT="refs/reify/warm-base"
BASE_KEY="$(printf '%s' "$(realpath -m "$(dirname "$BASE_DIR")")/$(basename "$BASE_DIR")" \
    | git hash-object --stdin)"
readonly BASE_KEY
_gen_pin_ref() {
    printf '%s/%s/%s\n' "$GEN_PIN_REF_ROOT" "$BASE_KEY" "$1"
}

# The sidecar files <base_dir>.gen.<N><suffix> of each gen (header items 4, 4b).
# Step 6's discovery and reap both read this one list: a sidecar Step 4b writes
# that is missing here outlives its gen, unseen.
readonly GEN_SIDECARS=(.basecommit .buildroot .lock)

# _gen_entry_number <path>: print N when <path> is the gen dir <base_dir>.gen.<N>
# or one of its GEN_SIDECARS; return 1 for anything else, a .partial staging dir
# included. The one parser of the gen naming scheme.
_gen_entry_number() {
    local rest="${1#"${BASE_DIR}.gen."}" n suffix sidecar
    n="${rest%%.*}"
    case "$n" in ''|*[!0-9]*) return 1 ;; esac
    suffix="${rest#"$n"}"
    for sidecar in '' "${GEN_SIDECARS[@]}"; do
        if [ "$suffix" = "$sidecar" ]; then
            printf '%s\n' "$n"
            return 0
        fi
    done
    return 1
}

# ── PROVENANCE GUARD (inv.9) ──────────────────────────────────────────────────
# Required for the normal refresh path (not --check-frag).
# Guard sequence (fail-closed — each refusal: actionable stderr, non-zero exit,
# NO swap, base untouched):
#   1. Resolve git worktree = dirname(advancing_target_dir)
#   2. Refuse if not inside a git worktree
#   3. Refuse if git status non-empty (WIP = uncommitted TRACKED changes;
#      --untracked-files=no ignores untracked target/ etc., matching the
#      orchestrator dirty-start semantics from CLAUDE.md)
#   4. Refuse if --landed-commit is absent
#   5. Refuse if git rev-parse HEAD != the asserted sha (head mismatch)
#   6. Refuse if $LANDED_REF does not resolve, or the asserted sha is not an
#      ancestor of it (committed-but-unlanded work)
#   7. Refuse if <advancing>/reify-verify-attempt.json does not exist (nothing
#      records the tree the target was built from), or its tree_oid is not
#      byte-equal to X^{tree}, X being the built-at commit: $BUILT_AT_PIN_REF when
#      it resolves to a commit, else the asserted sha (target built from another
#      tree)
_prov_wt="$(dirname "$ADVANCING_DIR")"
if ! git -C "$_prov_wt" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    err "Provenance guard: <advancing_target_dir> is not inside a git worktree: $ADVANCING_DIR"
    err "  Worktree resolved as: $_prov_wt"
    err "The advancing target must be a subdirectory of a git worktree. Refusing to swap."
    exit 1
fi
_prov_status="$(git -C "$_prov_wt" status --porcelain --untracked-files=no 2>/dev/null)"
if [ -n "$_prov_status" ]; then
    err "Provenance guard: advancing worktree has uncommitted tracked changes (WIP detected)."
    err "  Worktree: $_prov_wt"
    _prov_dirty_head="$(printf '%s\n' "$_prov_status" | head -5)"
    err "  Dirty tracked files (first 5):"
    printf '%s\n' "$_prov_dirty_head" | while IFS= read -r _line; do
        err "    $_line"
    done
    err "Refusing to promote a task lane with WIP. Commit or clean tracked changes first."
    # This refusal fires INSIDE a warm lane, so the remedy it names is read by
    # exactly the population that filled the shared WIP stack. Naming the reason
    # here (not just the remedy) is the point: that stack is ONE ref in the one
    # shared .git — it is not per-worktree — so parking WIP there hands it to
    # every other lane on the host (esc-5785-6). Wording deliberately avoids the
    # bare verb, which tests/infra/test_refresh_warm_base.sh Block I pins.
    err "  Do NOT park it on the shared LIFO WIP ref either: that ref lives in the one"
    err "  shared .git and is not per-worktree, so every lane on this host shares it."
    err "  Rule and reach: CLAUDE.md, \"Warm lanes\"."
    exit 1
fi
if [ -z "$LANDED_COMMIT" ]; then
    err "Provenance guard: --landed-commit <sha> is required (provenance assertion missing)."
    err "  Pass the sha of a commit already on $LANDED_REF that is also the advancing worktree's HEAD:"
    err "    --landed-commit <sha>    (check: git merge-base --is-ancestor <sha> $LANDED_REF)"
    err "This assertion prevents task-lane WIP and ensures the advancing HEAD is known."
    err "Only a clean worktree at a commit already landed on $LANDED_REF may advance the base."
    exit 1
fi
_prov_head="$(git -C "$_prov_wt" rev-parse HEAD 2>/dev/null)"
if [ "$_prov_head" != "$LANDED_COMMIT" ]; then
    err "Provenance guard: advancing worktree HEAD does not match --landed-commit assertion."
    err "  Expected HEAD (--landed-commit): $LANDED_COMMIT"
    err "  Actual HEAD (git rev-parse):     $_prov_head"
    err "  Worktree: $_prov_wt"
    err "HEAD mismatch: pass the correct landed commit sha via --landed-commit."
    exit 1
fi
_prov_main="$(git -C "$_prov_wt" rev-parse --verify --quiet "${LANDED_REF}^{commit}" 2>/dev/null || true)"
if [ -z "$_prov_main" ]; then
    err "Provenance guard: $LANDED_REF does not resolve in the advancing worktree's repository."
    err "  Worktree: $_prov_wt"
    err "Landed-ness of --landed-commit cannot be verified. Refusing to swap (fail-closed)."
    exit 1
fi
_prov_ancestry_rc=0
git -C "$_prov_wt" merge-base --is-ancestor "$LANDED_COMMIT" "$_prov_main" || _prov_ancestry_rc=$?
if [ "$_prov_ancestry_rc" -gt 1 ]; then
    err "Provenance guard: could not evaluate whether --landed-commit is an ancestor of $LANDED_REF (git rc=$_prov_ancestry_rc)."
    err "  --landed-commit: $LANDED_COMMIT"
    err "  $LANDED_REF: $_prov_main"
    err "  Worktree: $_prov_wt"
    err "Landed-ness of --landed-commit cannot be verified. Refusing to swap (fail-closed)."
    exit 1
fi
if [ "$_prov_ancestry_rc" -eq 1 ]; then
    err "Provenance guard: --landed-commit has not landed: it is not an ancestor of $LANDED_REF (inv.9)."
    err "  --landed-commit: $LANDED_COMMIT"
    err "  $LANDED_REF: $_prov_main"
    err "  Worktree: $_prov_wt"
    err "Only a commit already landed on $LANDED_REF may advance the base;"
    err "committed-but-unlanded lane work must not. Refusing to swap."
    exit 1
fi

# Guard step 7 (header item 1): the sidecar's recorded tree against the built-at
# commit's tree, BUILT_AT_TREE.
_assert_built_tree_is_built_at_tree() {
    local wt="$1" advancing="$2"
    local sidecar="$advancing/reify-verify-attempt.json" built
    if [ ! -e "$sidecar" ]; then
        err "Provenance guard: the advancing target has no build-provenance sidecar (inv.9)."
        err "  Missing sidecar: $sidecar"
        err "  built-at commit: $BUILT_AT ($(_built_at_label))"
        err "  --landed-commit: $LANDED_COMMIT"
        err "  Worktree:        $wt"
        err "Nothing records the tree this target was built from."
        _err_built_tree_remedy "$wt"
        if [ "$BUILT_AT_PIN" != "commit" ]; then
            err "or, for a genuinely cold base, run scripts/seed-warm-base-initial.sh, which"
            err "stamps its own cold build."
        fi
        err "Refusing to swap."
        exit 1
    fi
    built="$(sed -n 's/.*"tree_oid"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$sidecar" 2>/dev/null || true)"
    built="${built%%$'\n'*}"
    [ "$built" = "$BUILT_AT_TREE" ] && return 0
    err "Provenance guard: the advancing target was built from a different tree than the built-at commit (inv.9)."
    err "  Sidecar:         $sidecar"
    _err_built_tree_mismatch "$wt" "$built"
    err "Refusing to swap."
    exit 1
}

# The anti-WIP arm above binds --landed-commit alone; the built-at commit only
# labels the build.
_resolve_built_at "$_prov_wt" "$LANDED_COMMIT"
_assert_built_tree_is_built_at_tree "$_prov_wt" "$ADVANCING_DIR"
info "Provenance guard: OK (worktree clean, HEAD=$_prov_head, landed on $LANDED_REF; built at $BUILT_AT, $(_built_at_label))"

# ── EXIT trap: clean up .gen.*.partial + restore prior base on failure ────────
# State variables set during the swap; used by the trap for targeted recovery.
_SWAP_PRIOR_LINK=""     # prior symlink target (if base was a symlink pre-swap)
_SWAP_BOOTSTRAP_DIR=""  # if bootstrap renamed a real base dir to a gen dir

_cleanup_on_exit() {
    local exit_code=$?
    [ $exit_code -eq 0 ] && return
    if [ -n "${BASE_DIR:-}" ]; then
        # Restore prior base state on failure:
        if [ -n "${_SWAP_BOOTSTRAP_DIR:-}" ] \
           && [ -d "${_SWAP_BOOTSTRAP_DIR}" ] \
           && [ ! -e "${BASE_DIR}" ] && [ ! -L "${BASE_DIR}" ]; then
            # Bootstrap case: real dir was renamed to a gen dir but the swap
            # did not complete — restore the original real dir.
            mv "${_SWAP_BOOTSTRAP_DIR}" "${BASE_DIR}" 2>/dev/null || true
        elif [ -n "${_SWAP_PRIOR_LINK:-}" ] && [ ! -L "${BASE_DIR}" ]; then
            # Symlink case: base was a symlink before but ln -sfn failed mid-swap
            # (extremely unlikely) — restore the prior symlink target.
            ln -sfn "${_SWAP_PRIOR_LINK}" "${BASE_DIR}" 2>/dev/null || true
        fi
        # Clean up all .gen.*.partial staging dirs left by this run
        for _p in "${BASE_DIR}.gen."*.partial; do
            [ -d "$_p" ] && rm -rf "$_p" 2>/dev/null || true
        done
    fi
}
trap _cleanup_on_exit EXIT

# ── main refresh — D10 symlink-gen swap ────────────────────────────────────────
info "refresh-warm-base.sh: advancing=$ADVANCING_DIR  base=$BASE_DIR"

# Pre-clean stale .gen.*.partial dirs from a prior interrupted run (SIGKILL/power-loss).
for _stale_p in "${BASE_DIR}.gen."*.partial; do
    [ -d "$_stale_p" ] || continue
    info "Pre-clean: removing stale partial gen dir: $_stale_p"
    rm -rf "$_stale_p" 2>/dev/null || true
done

# Step 1: compute the next generation index N, one past the highest gen DIR.
# Sidecars do not count: every leftover belongs to a gen older than the live
# gen, and the live gen's dir exists.
_gen_max=0
for _eg in "${BASE_DIR}.gen."*; do
    [ -d "$_eg" ] || continue
    _gn="$(_gen_entry_number "$_eg")" || continue
    [ "$_gn" -gt "$_gen_max" ] && _gen_max="$_gn"
done
_next_gen=$(( _gen_max + 1 ))
info "Next generation: ${_next_gen} (max existing: ${_gen_max})"

# Step 2: bootstrap — if <base> is a pre-existing REAL dir (not a symlink),
# rename it to a retired gen dir BEFORE building the new gen.
# INVARIANT: NEVER rename over a populated dir (ENOTEMPTY); the next-gen index
# is computed first, so the target name does not exist yet.
# (A dir→new-name rename is always safe regardless of the dir's content.)
if [ -d "$BASE_DIR" ] && [ ! -L "$BASE_DIR" ]; then
    _retire_gen_dir="${BASE_DIR}.gen.${_next_gen}"
    info "Bootstrap: renaming pre-existing base to retired gen ${_next_gen} ..."
    info "  $BASE_DIR -> $_retire_gen_dir"
    mv "$BASE_DIR" "$_retire_gen_dir"
    _SWAP_BOOTSTRAP_DIR="$_retire_gen_dir"
    _next_gen=$(( _next_gen + 1 ))
    info "New generation index after bootstrap: ${_next_gen}"
elif [ -L "$BASE_DIR" ]; then
    # Record prior symlink target for recovery in the EXIT trap
    _SWAP_PRIOR_LINK="$(readlink "$BASE_DIR")"
fi

# Step 3: reflink-copy advancing → <base>.gen.<N>.partial (staging dir).
# fail-closed: --reflink=always, never auto (invariant P2).
_new_gen_dir="${BASE_DIR}.gen.${_next_gen}"
_new_gen_partial="${_new_gen_dir}.partial"
info "Copying $ADVANCING_DIR -> $_new_gen_partial (--reflink=always) ..."
if ! cp -a --reflink=always "$ADVANCING_DIR" "$_new_gen_partial"; then
    err "cp --reflink=always failed — the target filesystem may not support reflinks."
    err "Refusing to fall back to a non-reflink copy (invariant P2)."
    exit 1
fi
ok "Reflink copy complete (gen ${_next_gen})."

# Step 3a: drop canonical-build-path invocation files from the staging copy
# (header item 2a). Called plainly, like Steps 3b-3d, so set -e aborts on failure.
"$_SCRIPT_DIR/drop-canon-invocation-files.py" "$_new_gen_partial" >&2

# Step 3b: prune unconsulted units from the staging copy (header item 2b).
# Called plainly, with no `if` or `||`, so set -e aborts on any failure (a
# missing sibling included) before the rename below; the EXIT trap then drops
# the partial.
"$_SCRIPT_DIR/prune-unconsulted-target.sh" --window-days 7 --prune-dead-unit-records \
    --atime-probe "$ADVANCING_DIR" "${_new_gen_partial}/debug"

# Step 3c: evict build-script runs the advancing worktree's cargo would rerun
# (header item 2c). Called plainly, like Step 3b, so set -e aborts on any
# failure (a missing sibling included) before the rename below.
"$_SCRIPT_DIR/evict-dirty-target-units.py" --build-root "$_prov_wt" "$_new_gen_partial"

# Step 3d: evict tree-sitter-reify build-script runs whose input stamp disagrees
# with the promoted tree (header item 2d). Called plainly, like Steps 3b/3c, so
# set -e aborts on any failure (a missing sibling included) before the rename.
"$_SCRIPT_DIR/tree-sitter-freshness.sh" evict-stale --build-root "$_prov_wt" "$_new_gen_partial" >&2

# Step 4: rename staging dir to the final gen dir (dir→new-name rename, safe).
info "Finalizing: $_new_gen_partial -> $_new_gen_dir"
mv "$_new_gen_partial" "$_new_gen_dir"

# Step 4b: write the authoritative per-gen built-at stamp: the commit whose tree
# the provenance guard matched against the sidecar (header item 4).
# Written AFTER the partial→gen rename (gen dir is final) and BEFORE the symlink
# swap (Step 5), so the stamp is present the instant the symlink flips — no
# concurrent reader can observe the gen without its .basecommit sibling.
#
# PER-GEN (not a single overwritten file): a consuming clone resolves the symlink
# to gen.N, pins it with `flock -s`, and reads gen.N's OWN .basecommit — coherent
# with the exact artifacts it is cloning, even while a concurrent refresh advances
# to gen.N+1 (inv.8 base-coherence, TOCTOU-free).
#
# Consumed by seed-warm-lane.sh as the authoritative delta-touch base (priority
# over the legacy .warm-base-meta BASE_COMMIT, which is drift-prone).
# See design decision in .task/plan.json and esc-3468-75.
printf '%s' "$BUILT_AT" > "${_new_gen_dir}.basecommit"

# Step 4b (cont.): write the per-gen build-worktree stamp alongside .basecommit.
# Value = realpath of _prov_wt (the advancing worktree ROOT, already resolved by
# the inv.9 provenance guard above) — the worktree under which this gen's test
# binaries were compiled, and thus the worktree path baked into any env!("CARGO_
# MANIFEST_DIR") (and allied CARGO_* path macro) call in their sources.
# Same per-gen / TOCTOU-free properties as .basecommit (written before the Step 5
# symlink swap, reaped alongside its gen in the Step 6 GC).
# Consumed by seed-warm-lane.sh to detect when the recorded build-worktree path
# differs from the consuming lane, so it can relink the affected env!()-baked-path
# test/bench binaries (task 4983, esc-4906-57).
printf '%s' "$(realpath -m "$_prov_wt")" > "${_new_gen_dir}.buildroot"

# Step 4b (cont.): the gen's reader lock, created with the gen (header item 4b).
touch "${_new_gen_dir}.lock"

# Step 4c: pin the built-at stamp (header item 4c). Called plainly, so set -e
# aborts the refresh, and the EXIT trap restores the prior base, if it fails.
git -C "$_prov_wt" update-ref -m "refresh-warm-base: pin gen.${_next_gen} built-at" \
    "$(_gen_pin_ref "$_next_gen")" "$BUILT_AT"

# Step 5: atomic whole-tree symlink swap.
# ln -sfn is atomic on Linux: symlink(2) to temp + rename(2) replaces the link.
# No compiled renameat2 helper needed — shell-only, FS-agnostic default.
info "Atomically re-pointing base symlink -> $_new_gen_dir"
ln -sfn "$_new_gen_dir" "$BASE_DIR"
ok "Base symlink updated: $BASE_DIR -> $(readlink "$BASE_DIR")"

# Step 6: reader-refcount GC — sweep retired gens and rm those with no reader.
#
# Convention (D8 seam): a consuming clone MUST hold `flock -s <base>.gen.<N>.lock`
# for the duration of its `cp -a --reflink` walk of that pinned gen dir.
# This separates two distinct refcounts:
#   - Reader-refcount (dir-entry governs): WHEN the dir ENTRY may be rm'd.
#     Removing an entry a live clone has not yet openat'd would ENOENT the clone
#     mid-walk. flock -s holds this refcount open; we try flock -n -x here.
#   - XFS extent-refcount (kernel governs): frees CoW extents on last file close.
#     This is automatic and orthogonal to when we rm the dir entry.
# reify ships the GC (rm side); DF ζ holds the shared lock during its clone walk
# (D8 'reify ships primitives, DF wires consumers' seam).

# _gc_reap_gen <N>: reap one retired gen (header item 6). The exclusive lock is
# held ACROSS the rm, so no reader can pin the gen mid-deletion; a held shared
# lock fails flock -n with the distinct exit 75 and defers the reap to the next
# refresh. Any other failure (an unopenable lock, an rm that fails) is warned
# about and retried there too: the gen's dir or sidecars still exist, so the next
# sweep finds it. flock(1) creates a missing lock file itself.
_gc_reap_gen() {
    local n="$1" gen="${BASE_DIR}.gen.$1" had_dir=0 rc=0 sidecar
    local -r lock_held=75
    [ -d "$gen" ] && had_dir=1
    flock -E "$lock_held" -n -x "${gen}.lock" rm -rf "$gen" || rc=$?
    if [ "$rc" = "$lock_held" ]; then
        info "GC: skipping retired gen (reader in-flight): $gen"
        return 0
    elif [ "$rc" != 0 ]; then
        warn "GC: could not reap retired gen (flock/rm exit $rc), retrying at the next refresh: $gen"
        return 0
    fi
    git -C "$_prov_wt" update-ref -d "$(_gen_pin_ref "$n")" 2>/dev/null || true
    for sidecar in "${GEN_SIDECARS[@]}"; do
        if [ "$sidecar" != .lock ]; then
            rm -f "${gen}${sidecar}" || warn "GC: could not remove ${gen}${sidecar}; the next refresh retries it"
        fi
    done
    rm -f "${gen}.lock" || warn "GC: could not remove ${gen}.lock; the next refresh retries it"
    if [ "$had_dir" = 1 ]; then
        info "GC: reaping retired gen (no active reader): $gen"
    else
        info "GC: reaping orphaned sidecars of retired gen (dir already gone): $gen"
    fi
}

# Every gen number among the gen dirs and their sidecars, the live gen excepted.
_gc_live_gen="$(readlink "$BASE_DIR")"
declare -A _gc_gens=()
for _gc_entry in "${BASE_DIR}.gen."*; do
    _gc_n="$(_gen_entry_number "$_gc_entry")" || continue
    [ "${BASE_DIR}.gen.${_gc_n}" = "$_gc_live_gen" ] && continue
    _gc_gens["$_gc_n"]=1
done
for _gc_n in "${!_gc_gens[@]}"; do
    _gc_reap_gen "$_gc_n"
done

# Step 7: self-description stamps (sibling files adjacent to the symlink, as before)
printf '%s' "$RUSTFLAGS_VAL" > "$BASE_DIR.rustflags"
printf '%s' "$INVOCATION_VAL" > "$BASE_DIR.invocation"

ok "Base refreshed at $BASE_DIR (gen ${_next_gen})"
