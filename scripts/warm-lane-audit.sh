#!/usr/bin/env bash
# scripts/warm-lane-audit.sh — Standalone, timer-friendly audit/telemetry
# report for the warm-lane CoW pool. Read-only observability: never mutates a
# lane and never gates dispatch/reclaim/merge (PRD §9.5 inv.12).
#
# Part of PRD docs/prds/warm-lane-pool-sizing-lifecycle.md §9.1, §10 B1/B2.
# Consumer: reify ζ (integration gate), dark-factory θ (soft-floor dispatch
# throttle), and the operator.
#
# Usage:
#   scripts/warm-lane-audit.sh [--mount WORKTREES_DIR] [--format table|json] \
#       [--status-cmd CMD] [--stale-age-min N] [--main-ref REF] [--safety N]
#
# For each resident worktree under --mount (lanes _lane-*/_spec-* and orphan
# git-worktree dirs), emits: lane · role · live (LIVE|IDLE) · assigned
# (ASSIGNED|RELEASED|QUARANTINED|UNKNOWN) · pin (the RAW backing status of a
# reserved-but-idle lane's holder, `unknown` if unresolvable, `-` when the
# lane is not pinned) · branch ·
# backing-task-status (terminal|non-terminal|unknown) · recoverable
# (LANDED|PUSHED|ORPHAN) · dirty (clean|residue-only|wip) · divergent_gib ·
# age_min · classification (LIVE|PINNED|QUARANTINED|RECLAIMABLE|LEAKED|
# PRESERVED-OK, ranked in that order) ·
# plan_sync (OK|REWRITTEN|STRANDED|UNKNOWN|`-`) ·
# plan_task (MATCH|MISMATCH|`-`).
#
# `live`, `assigned` and `pin` answer THREE independent questions, and are
# three columns for that reason: is a consumer PROCESS holding this lane's
# flock; has the pool RESERVED it (read from the orchestrator's own record at
# <state-dir>/<lane>.json, never inferred from the lock); and, when it is
# reserved with nothing running, WHO holds it.
#
# `plan_sync` answers a FOURTH, orthogonal question -- does the lane's ref
# still hold the work its plan says it committed? -- by testing the lane's HEAD
# against the ANCHOR in <lane>/.task/plan.json: the plan-order-last done entry
# (prerequisites then steps) carrying a commit. It is a CROSS-CUT, never a
# `classification` verdict, because ref integrity is orthogonal to occupancy: a
# stranded lane can be LIVE, PINNED or RECLAIMABLE at the same time (task 5876,
# esc-5866-8).
#
# Two summary lines follow the per-lane rows:
#
#     HEADROOM resident=… live=… pinned=… quarantined=… free=… assigned=…
#              state_unknown=… reclaimable=… leaked=… leak_unknown=…
#              divergent_gib=… free_gib=… budget_gib=… plan_stranded=…
#              plan_unknown=… plan_rewritten=… plan_mismatch=… stash_entries=…
#              stash_unknown=…
#     PINNED   total=… pending=… infra-hold=… blocked=… terminal=… other=…
#              unknown=…
#     STASH    total=… unknown=…
#     STASH    entry ref=… branch=… message=…      (one line per entry)
#
# HEADROOM's occupancy figures are an ORDERED, mutually exclusive PARTITION --
# `resident = live + pinned + quarantined + free`, with `free` the residue --
# while `assigned`, `state_unknown`, the four `plan_*` fields,
# `stash_entries` and `stash_unknown` are CROSS-CUTS never added into it (see
# the counter block at the resident walk, which is where that identity is
# enforced). PINNED breaks `pinned` down by WHY each pin is held: a fixed,
# closed bucket vocabulary in a fixed order, always emitted, zeros included
# (JSON: a sibling "pinned_by_status" object whose total is headroom.pinned).
# STASH is the shared stash stack -- HOST-scoped, not per-lane, since refs/stash
# is one ref in the shared common git dir -- always emitted, zeros included
# (JSON: headroom.stash_entries / headroom.stash_unknown plus a sibling
# "stash_stack" array). stash_unknown=1 marks a stack that could not be
# measured, so its stash_entries=0 is not an all-clear. Read-only
# and NON-GATING, like everything else here; see the emit block for why.
#
# Why the columns are split this way, the two pool misreads that motivated it,
# and how to read a PINNED-heavy pool: docs/notes/warm-lane-audit-runbook.md.
#
# Options (env defaults shown):
#   --mount DIR           Warm-lane worktrees dir (env: REIFY_WARM_LANE_MOUNT;
#                         shared with warm-lane-preflight.sh / warm-lane-gc.sh).
#                         A nonexistent/empty mount reports resident=0 (not
#                         an error — this script is advisory-only).
#   --format table|json  Output format (default: table).
#   --status-cmd CMD     Backing-task status oracle: invoked as `<cmd> <id>`,
#                         expected to print a status (e.g. done/cancelled/
#                         pending) to stdout. Empty output or a non-zero exit
#                         is treated as unknown. Default: REIFY_LANE_LEAK_STATUS_CMD
#                         (the same oracle warm-lane-preflight.sh Check 6 /
#                         warm-lane-gc.sh consume — D6, no new status plumbing).
#   --stale-age-min N     Minutes; a LEAKED candidate is stale when
#                         age_min >= N (env: REIFY_WARM_LANE_AUDIT_STALE_AGE_MIN;
#                         default: 60).
#   --main-ref REF        Git ref for "main" (env: REIFY_WARM_LANE_AUDIT_MAIN_REF;
#                         default: main).
#   --safety N            Dimensionless divisor for budget_gib = floor(free_gib
#                         / safety) (env: REIFY_WARM_LANE_AUDIT_SAFETY; default:
#                         1.5, mirroring the illustrative safety factor in PRD
#                         §9.2's worked example). Must be > 0.
#   -h, --help            Print this message and exit.
#
# Additional env knobs (no dedicated CLI flag):
#   REIFY_WARM_LANE_AUDIT_DF             df command override (default: df),
#                                         mirrors REIFY_WARM_LANE_DISK_GUARD_DF.
#   REIFY_WARM_LANE_AUDIT_FLOCK          flock command override (default:
#                                         flock), mirrors
#                                         REIFY_WARM_LANE_LOCK_GUARD_FLOCK.
#   REIFY_WARM_LANE_AUDIT_STASH_REPO     Repo to query for the shared stash
#                                         stack (default: the first resident
#                                         lane that resolves as a git worktree
#                                         -- refs/stash is shared, so one query
#                                         answers for the pool). Unresolvable,
#                                         not a git worktree, or a failed query
#                                         => stash_entries=0 with
#                                         stash_unknown=1, plus a stderr note
#                                         naming the cause; still exit 0.
#   REIFY_WARM_LANE_AUDIT_RESIDUE_GLOB   Glob (or comma-separated globs)
#                                         matching "residue" dirty paths that
#                                         don't count as unrecoverable WIP
#                                         (default: data/queue/*.db*, the
#                                         §2/D1 write_queue.db residue).
#   REIFY_WARM_LANE_AUDIT_STATE_DIR      Directory holding the orchestrator's
#                                         durable per-lane assignment records
#                                         <lane>.json (default:
#                                         <mount>/.lane-state, dark-factory's
#                                         LANE_STATE_DIRNAME). Read-only; a
#                                         missing dir is not an error (every
#                                         lane simply reports
#                                         assigned=UNKNOWN -- see A5).
#
# Exit codes:
#   0  — Always, on every valid invocation (advisory/observability — this
#        script must never gate anything; PRD §9.5 inv.12). A status-lookup
#        failure, a df/du measurement failure, or a nonexistent/empty mount
#        all degrade gracefully rather than aborting.
#   2  — Usage error: unknown flag, missing flag value, invalid --format/
#        --stale-age-min/--safety.
#
# Invariants:
#   A1 — read-only: never mutates a lane (no reset/rm/reclaim). This binds
#        BOTH on-disk surfaces the audit touches, and identically:
#          · the LIVE/IDLE probe (lane_lock_probe, scripts/lib_lane_lock.sh)
#            opens an EXISTING <dir>.lock read-only and never creates a
#            missing one;
#          · the assignment-state read opens an EXISTING
#            <state-dir>/<lane>.json read-only and never creates the record
#            OR the directory -- neither a default <mount>/.lane-state nor an
#            explicitly-pointed-at REIFY_WARM_LANE_AUDIT_STATE_DIR.
#        No `>`-open, touch, or mkdir occurs anywhere on either path; an
#        advisory reader that materializes pool state is not a reader.
#   A2 — the flock -n -s (shared) probe is non-blocking and released
#        immediately. A shared request still correctly detects LIVE (a
#        live consumer's exclusive flock blocks a new shared request too),
#        but never contends with another concurrent reader (e.g. a second
#        audit run) — only a genuine writer's non-blocking attempt could
#        ever be perturbed, and only for the instant this probe's fd is
#        open. A1's and A2's guarantees over that probe are the SHARED
#        helper's: lane_lock_probe in scripts/lib_lane_lock.sh is the one
#        implementation, used identically by scripts/warm-lane-lock-guard.sh.
#        What stays THIS script's own is the fail direction below.
#   A3 — a status-lookup failure degrades that lane to `unknown` (never
#        aborts, never reclassifies as reclaimable/leaked). When this
#        suppresses what would otherwise be a LEAKED verdict, the lane is
#        still reported PRESERVED-OK (conservative default), but a stderr
#        warning fires and the lane is counted in the HEADROOM
#        `leak_unknown` field, so "no leaks" stays distinguishable from
#        "leaks could not be evaluated". The liveness probe degrades the
#        same way and UNIFORMLY: any cause that makes it unmeasurable — a
#        broken or missing flock, an unreadable lock file — counts that lane
#        LIVE with a stderr warning, fail-CLOSED. (Until task 5738 this was
#        inconsistent: a broken flock read LIVE, but an unreadable lock file
#        fell through to IDLE, silently fail-OPEN on the same axis.)
#        scripts/warm-lane-lock-guard.sh takes the OPPOSITE direction on the
#        identical state, deliberately; why each is right for its own
#        consumer is stated once, in seam doc §3.
#   A4 — `stale` is always the relation age_min >= stale_age_min against the
#        declared knob — never an inline/undeclared literal.
#   A5 — the assignment-state read is fail-safe: a missing state dir, a
#        missing/unreadable record, corrupt JSON, or an unrecognized `state`
#        value all degrade that lane to `assigned=UNKNOWN`. It never aborts
#        and never invents an assignment. An UNKNOWN lane is never counted
#        pinned, quarantined or assigned; an idle one falls to the partition
#        residue `free` (the conservative reading), a live one is counted
#        `live` like any other. Such lanes are surfaced separately -- a stderr
#        warning naming the lane, which of those causes fired
#        (no-readable-record | unparseable-record | unrecognized-state:<raw>;
#        see _read_lane_assignment), and which bucket it was counted in, plus
#        the HEADROOM state_unknown field -- so "no pins" stays distinguishable
#        from "pins could not be evaluated", the same treatment A3 gives an
#        unresolvable backing-task status. A state dir that is absent ENTIRELY
#        warns ONCE for the directory instead of once per lane, so the per-lane
#        naming keeps meaning "this lane, unlike its neighbours".
#   A6 — the plan-record read is fail-safe and read-only. A missing,
#        unreadable or corrupt <lane>/.task/plan.json, an anchor commit absent
#        from the object DB, or an anchor whose patch equivalence cannot be
#        decided, all degrade that lane to `plan_sync=UNKNOWN`; it never
#        aborts, never creates the `.task/` dir or the record (guaranteed by
#        _plan_record, exactly as A1's guarantee is by _lane_record), and
#        NEVER accuses a strand it cannot evidence -- an absent anchor object
#        is UNKNOWN, never STRANDED (see _read_plan_sync's resolution order for
#        why that ordering is the whole invariant). "Nothing recorded yet"
#        stays the distinct `-` sentinel, so a fresh lane's all-pending plan
#        never inflates the unknown count and buries the records that genuinely
#        could not be read. A non-ancestor anchor whose PATCH is still in
#        HEAD's history is REWRITTEN, never STRANDED: the workflow rebases
#        routinely, so accusing every rewritten sha would bury the real signal
#        under the pool's own steady state (esc-5876-1 measured 36 of 67
#        plan-carrying lanes non-ancestor and none of them missing work).
#        This script never REPAIRS a strand it finds: recovery requires knowing
#        which dangling commits belong to which task, and a wrong reflog-based
#        repoint destroys the evidence a root-cause depends on. Ref repair
#        belongs to the lane lifecycle and to a human (A1; PRD §9.5 inv.12).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# shellcheck source=scripts/lib_portable.sh
source "$SCRIPT_DIR/lib_portable.sh"

# The liveness probe itself — shared with scripts/warm-lane-lock-guard.sh,
# which applies the OPPOSITE fail direction to the same measurement.
# shellcheck source=scripts/lib_lane_lock.sh
source "$SCRIPT_DIR/lib_lane_lock.sh"

# ── log helpers (all write to stderr) ─────────────────────────────────────────
info()  { printf '\033[1;34m[info]\033[0m  %s\n' "$*" >&2; }
ok()    { printf '\033[1;32m[ok]\033[0m    %s\n' "$*" >&2; }
warn()  { printf '\033[1;33m[warn]\033[0m  %s\n' "$*" >&2; }
err()   { printf '\033[1;31m[error]\033[0m %s\n' "$*" >&2; }

# ── usage ──────────────────────────────────────────────────────────────────────
_usage() {
    cat >&2 <<EOF
Usage: $(basename "$0") [--mount DIR] [--format table|json] [--status-cmd CMD]
                       [--stale-age-min N] [--main-ref REF] [--safety N]

  Standalone, timer-friendly audit/telemetry report for the warm-lane CoW
  pool. Read-only: never mutates a lane; never gates dispatch/reclaim/merge.

  Per-lane columns:
    live      LIVE|IDLE — is a consumer PROCESS holding the lane's exclusive
              flock right now? Liveness only; NOT the assignment state.
    assigned  ASSIGNED|RELEASED|QUARANTINED|UNKNOWN — has the pool RESERVED
              this lane? Read from the orchestrator's own record at
              \$REIFY_WARM_LANE_AUDIT_STATE_DIR/<lane>.json (default:
              <mount>/.lane-state). Unresolvable => UNKNOWN, never an error.
    pin       For a lane that is ASSIGNED but not LIVE (reserved, nothing
              running): the RAW backing status of the task holding it, e.g.
              pending / infra-hold / in-progress / done. \`unknown\` when it
              cannot be resolved; \`-\` when the lane is not pinned.
    plan_sync OK|REWRITTEN|STRANDED|UNKNOWN|\`-\` — does the lane's ref still
              hold the work its plan says it committed? Tests HEAD against the
              ANCHOR in <lane>/.task/plan.json (the plan-order-last done entry
              carrying a commit). OK: the anchor is an ancestor of HEAD.
              REWRITTEN: it is not, but an equivalent PATCH is in HEAD's
              history — a routine rebase, benign, and the expected steady
              state. STRANDED: it is not, and no equivalent patch exists
              anywhere in HEAD — the work is genuinely off the branch.
              \`-\` means nothing was recorded yet; UNKNOWN means it could not
              be evaluated. A non-ancestor anchor ALONE is not evidence of
              lost work; only STRANDED is, and even then it is an
              investigate-then-escalate signal, never an auto-repair trigger.
    plan_task MATCH|MISMATCH|\`-\` — does the lane's branch-derived task id
              equal the plan's own task_id? A SECOND, orthogonal signature:
              plan_sync sees a ref whose TIP was clobbered, plan_task sees a
              lane bound to the WRONG BRANCH. \`-\` when there is no
              comparison to make (detached HEAD, non-\`task/\` branch, or no
              task_id in the plan) — never MISMATCH.

  Classification, ranked: LIVE > PINNED > QUARANTINED >
  RECLAIMABLE|LEAKED|PRESERVED-OK -- the HEADROOM partition's order exactly.
  A PINNED or QUARANTINED lane is never additionally reported LEAKED.

  Summary lines:
    HEADROOM  occupancy is an ordered, exclusive PARTITION --
              resident = live + pinned + quarantined + free -- so \`free\` is
              the residue and never absorbs a reserved-but-idle lane.
              \`assigned\`, \`state_unknown\` and \`plan_stranded\` /
              \`plan_unknown\` / \`plan_rewritten\` / \`plan_mismatch\` are
              cross-cuts, not partition members: they may overlap any bucket.
              So are \`stash_entries\` / \`stash_unknown\` (1 = not measured).
              plan_rewritten
              counts routine rebases and is expected to DOMINATE a healthy
              pool — it is emitted so the stranded figure is readable in
              proportion to it, and needs no action.
    PINNED    why the pins are held: total + the fixed buckets pending,
              infra-hold, blocked, terminal, other, unknown. Always emitted,
              zeros included.

  Options:
    --mount DIR           Warm-lane worktrees dir (default: \$REIFY_WARM_LANE_MOUNT).
    --format table|json   Output format (default: table).
    --status-cmd CMD      Backing-task status oracle (default:
                          \$REIFY_LANE_LEAK_STATUS_CMD).
    --stale-age-min N     Minutes before a candidate is stale (default:
                          \$REIFY_WARM_LANE_AUDIT_STALE_AGE_MIN or 60).
    --main-ref REF        Git ref for "main" (default: \$REIFY_WARM_LANE_AUDIT_MAIN_REF
                          or main).
    --safety N            Divisor for budget_gib = floor(free_gib / safety)
                          (default: \$REIFY_WARM_LANE_AUDIT_SAFETY or 1.5).
    -h, --help            Print this message and exit.

  Exit codes:
    0  — Always, on every valid invocation (advisory-only; never gates).
    2  — Usage error.
EOF
}

# ── defaults ───────────────────────────────────────────────────────────────────
MOUNT="${REIFY_WARM_LANE_MOUNT:-}"
FORMAT="table"
STATUS_CMD="${REIFY_LANE_LEAK_STATUS_CMD:-}"
STALE_AGE_MIN="${REIFY_WARM_LANE_AUDIT_STALE_AGE_MIN:-60}"
MAIN_REF="${REIFY_WARM_LANE_AUDIT_MAIN_REF:-main}"
SAFETY="${REIFY_WARM_LANE_AUDIT_SAFETY:-1.5}"
DF="${REIFY_WARM_LANE_AUDIT_DF:-df}"
FLOCK_BIN="${REIFY_WARM_LANE_AUDIT_FLOCK:-flock}"
RESIDUE_GLOB="${REIFY_WARM_LANE_AUDIT_RESIDUE_GLOB:-data/queue/*.db*}"
# Repo to query for the shared stash stack. Default (empty): the FIRST resident
# lane that resolves as a git worktree — refs/stash lives in the shared common
# git dir, so ONE query answers for the whole pool. Deliberately NO fallback to
# this script's own repo root: that would make the audit's own hermetic tests
# read the REAL, live shared stack.
STASH_REPO="${REIFY_WARM_LANE_AUDIT_STASH_REPO:-}"
# Resolved after arg parsing (the default is derived from the final --mount).
STATE_DIR="${REIFY_WARM_LANE_AUDIT_STATE_DIR:-}"

# ── arg parsing ────────────────────────────────────────────────────────────────
while [ $# -gt 0 ]; do
    case "$1" in
        -h|--help)
            _usage; exit 0 ;;
        --mount)
            [ $# -ge 2 ] || { err "--mount requires a value"; exit 2; }
            MOUNT="$2"; shift 2 ;;
        --format)
            [ $# -ge 2 ] || { err "--format requires a value"; exit 2; }
            FORMAT="$2"; shift 2 ;;
        --status-cmd)
            [ $# -ge 2 ] || { err "--status-cmd requires a value"; exit 2; }
            STATUS_CMD="$2"; shift 2 ;;
        --stale-age-min)
            [ $# -ge 2 ] || { err "--stale-age-min requires a value"; exit 2; }
            STALE_AGE_MIN="$2"; shift 2 ;;
        --main-ref)
            [ $# -ge 2 ] || { err "--main-ref requires a value"; exit 2; }
            MAIN_REF="$2"; shift 2 ;;
        --safety)
            [ $# -ge 2 ] || { err "--safety requires a value"; exit 2; }
            SAFETY="$2"; shift 2 ;;
        -*)
            err "Unknown flag: $1"
            err "Run '$(basename "$0") --help' for usage."
            exit 2 ;;
        *)
            err "Unexpected argument: $1"
            err "Run '$(basename "$0") --help' for usage."
            exit 2 ;;
    esac
done

# ── validate ───────────────────────────────────────────────────────────────────
case "$FORMAT" in
    table|json) : ;;
    *)
        err "Unknown --format: '$FORMAT' (expected table or json)."
        err "Run '$(basename "$0") --help' for usage."
        exit 2 ;;
esac

if ! printf '%s\n' "$STALE_AGE_MIN" | grep -qE '^[0-9]+$'; then
    err "--stale-age-min (or REIFY_WARM_LANE_AUDIT_STALE_AGE_MIN) is not a valid non-negative integer: '$STALE_AGE_MIN'."
    err "Run '$(basename "$0") --help' for usage."
    exit 2
fi

if ! printf '%s\n' "$SAFETY" | grep -qE '^[0-9]+(\.[0-9]+)?$' || ! awk -v s="$SAFETY" 'BEGIN{exit !(s>0)}'; then
    err "--safety (or REIFY_WARM_LANE_AUDIT_SAFETY) is not a valid positive number: '$SAFETY'."
    err "Run '$(basename "$0") --help' for usage."
    exit 2
fi

# The state dir defaults to <mount>/.lane-state, so it can only be resolved
# once --mount is final. An explicit REIFY_WARM_LANE_AUDIT_STATE_DIR wins and
# may point anywhere, including outside the mount.
if [ -z "$STATE_DIR" ] && [ -n "$MOUNT" ]; then
    STATE_DIR="$MOUNT/.lane-state"
fi

info "warm-lane-audit.sh: mount=$MOUNT format=$FORMAT stale_age_min=$STALE_AGE_MIN main_ref=$MAIN_REF safety=$SAFETY state_dir=$STATE_DIR"

# ── helper: is this dir a git worktree? ───────────────────────────────────────
_is_git_worktree() {
    local dir="$1"
    [ -d "$dir" ] || return 1
    git -C "$dir" rev-parse --git-dir >/dev/null 2>&1
}

# ── helper: role from the resident dir's basename ─────────────────────────────
# _lane-* -> lane; _spec-* -> spec; anything else (that is still a git
# worktree) -> orphan. Mirrors warm-lane-gc.sh's lane-glob/orphan bucketing.
_lane_role() {
    local name="$1"
    case "$name" in
        _lane-*) printf 'lane' ;;
        _spec-*) printf 'spec' ;;
        *) printf 'orphan' ;;
    esac
}

# ── helper: non-mutating LIVE/IDLE liveness probe (A1/A2/DD1) ─────────────────
# Measures LIVENESS and nothing else, which is why it feeds `live=` and NOT
# `assigned=`: a lane reserved for a task whose consumer is not running probes
# IDLE while remaining very much assigned (see _read_lane_assignment, the
# separate answer).
#
# The MEASUREMENT is `lane_lock_probe` in scripts/lib_lane_lock.sh, shared
# with scripts/warm-lane-lock-guard.sh: it answers IDLE / BUSY /
# UNMEASURABLE and carries no fail direction of its own. This script's
# contribution is the mapping below, and it fails CLOSED — an unmeasurable
# probe counts LIVE, where the guard sends the same state to IDLE. Why each
# direction is right for its own consumer: seam doc §3 —
# docs/design/merge-verify-lane-dispatch-seam.md.
#
# The warning reaches stderr even though the sole call site is a `$( )`:
# command substitution captures stdout only. It is the A3 ethos applied to
# this axis — every degradation is paired with a stderr warning, so "no
# leaks" stays distinguishable from "leaks could not be evaluated".
_probe_live() {
    local lock="$1"
    lane_lock_probe "$lock" "$FLOCK_BIN"
    case "$LANE_LOCK_PROBE_STATE" in
        BUSY) printf 'LIVE' ;;
        UNMEASURABLE)
            warn "lock probe unmeasurable for $lock ($LANE_LOCK_PROBE_DETAIL); counted LIVE (fail-CLOSED)."
            printf 'LIVE' ;;
        IDLE) printf 'IDLE' ;;
        # Total by construction, so the mapping cannot go silently partial under
        # a later edit to the lib's state set: an unrecognised state is itself
        # an unmeasurable probe, and takes this script's fail direction.
        *)
            warn "lock probe returned an unrecognised state '$LANE_LOCK_PROBE_STATE' for $lock; counted LIVE (fail-CLOSED)."
            printf 'LIVE' ;;
    esac
    return 0
}

# ── assignment state: read the orchestrator's own durable record (A5) ─────────
# _record_text <file>
# Slurps <file> with its newlines stripped, so indent=2 and compact records
# parse identically downstream. Returns NON-ZERO (printing nothing) when the
# file cannot be read at all -- the `no-readable-record` cause.
#
# The bytes are read ONCE and every scalar is then extracted from that in-memory
# snapshot, never by re-opening the file: see _read_lane_assignment for why a
# second read of these records is not merely wasteful but able to report a pair
# of values that never coexisted.
#
# `2>/dev/null` precedes the input redirection deliberately: bash applies
# redirections left to right, so the stderr redirect must already be in place to
# suppress the shell's own "No such file or directory" for a record that
# vanished after the guard.
_record_text() {
    local file="$1"
    local text
    text="$(tr -d '\n' 2>/dev/null < "$file")" || return 1
    printf '%s' "$text"
    return 0
}

# _record_scalar <record-text> <key>
# Prints the value of a flat top-level STRING scalar in an already-slurped
# record, or nothing on any miss (absent key, or a non-string value such as
# `null`).
#
# No jq/python3 dependency by design: this script has none today (it even
# hand-rolls _json_escape), is meant to run unattended (timer-friendly, PRD
# §13 Q3) and runs from the disk-pressure paths, and is forbidden from ever
# aborting -- a hard jq requirement would be a new environmental failure mode
# for an advisory-only tool. Only two flat top-level string scalars are ever
# needed (`state`, `task_id`).
#
# Two properties the regex depends on: the BARE double quote before <key> is
# what makes it safe against a value CONTAINING the key text (json escapes any
# inner quote as \", so `"state"` can only be a real key); and the required
# quotes make a `null` value yield empty -- the desired reading for an
# unassigned task_id.
_record_scalar() {
    local text="$1" key="$2"
    printf '%s' "$text" \
        | sed -n -E "s/.*\"${key}\"[[:space:]]*:[[:space:]]*\"([^\"]*)\".*/\1/p" \
        || true
    return 0
}

# _lane_record <lane>
# The ONLY site in this script that composes a state-record path. Prints
# <STATE_DIR>/<lane>.json when that record exists and is readable, and NOTHING
# otherwise -- so every caller's access is guarded by construction, and A1's
# non-creating guarantee has exactly one place it could be broken rather than
# one per caller. Purely existence/readability tests: no `>`-open, no touch, no
# mkdir, on either the directory or the record.
_lane_record() {
    local lane="$1"
    [ -n "$STATE_DIR" ] && [ -d "$STATE_DIR" ] || return 0
    local record="$STATE_DIR/$lane.json"
    [ -f "$record" ] && [ -r "$record" ] || return 0
    printf '%s' "$record"
    return 0
}

# _read_lane_assignment <lane>
# Resolves EVERYTHING this script needs from <lane>'s assignment record --
# <STATE_DIR>/<lane>.json, the pool's RESERVATION truth, wholly independent of
# the liveness probe -- from a SINGLE read, and publishes it in three globals:
#
#   LANE_ASSIGNED_STATE  ASSIGNED|RELEASED|QUARANTINED|UNKNOWN
#   LANE_UNKNOWN_CAUSE   why the state is UNKNOWN; EMPTY when it is not
#   LANE_RECORD_TASK_ID  the record's task_id ('' when absent, null, or unread)
#
# Globals, and one slurp, because the three values must describe ONE observation
# of ONE record. The orchestrator rewrites these records on every acquire and
# release, so a second read is a DIFFERENT INSTANT: re-deriving the cause would
# let a record that was absent during the first read and valid during the second
# report `assigned=UNKNOWN` paired with `unrecognized-state:<raw>` -- a cause the
# runbook tells operators to read as dark-factory LaneState schema drift, aiming
# triage at a schema problem that does not exist. Deriving all three from one
# in-memory snapshot makes the triple self-consistent by construction.
#
# The raw-state -> column mapping in the `case` below is the normative table (it
# lives in the code, not only in a comment). Raw values are dark-factory's
# LaneState enum (orchestrator/src/orchestrator/lane_lifecycle.py):
#   assigned, in_use              -> ASSIGNED     (reserved for a task)
#   released, seed, registered    -> RELEASED     (in the pool, not reserved)
#   quarantined                   -> QUARANTINED  (withheld from the pool)
#   anything else / unresolvable  -> UNKNOWN      (A5)
#
# A5 folds three DISTINCT causes into that one UNKNOWN column value, and they
# send an operator to three different places, so the stderr warning names which
# one fired rather than asserting a single guess:
#   no-readable-record        no state dir, or no readable <lane>.json there --
#                             the only cause that is a filesystem/permissions
#                             question, and the only one where the file an
#                             operator is told to look for may not exist.
#   unparseable-record        the record IS present and readable, but no `state`
#                             string could be read out of it -- a corrupt,
#                             truncated, or reshaped write.
#   unrecognized-state:<raw>  the record parsed and named a state this mapping
#                             does not know. Reported VERBATIM, because a mass
#                             state_unknown spike carrying one repeated raw
#                             value is the SCHEMA-DRIFT signal (a new
#                             dark-factory LaneState member), and no other cause
#                             looks like that.
# Each cause is set on the arm of the single `case` that produced it, so there
# is no second copy of the recognized-state table to drift out of sync.
#
# The read is strictly NON-CREATING, exactly as the <dir>.lock probe never
# creates a lock (A1) -- guaranteed by _lane_record, which yields a path only
# for a record that already exists and is readable.
LANE_ASSIGNED_STATE='UNKNOWN'
LANE_UNKNOWN_CAUSE=''
LANE_RECORD_TASK_ID=''
_read_lane_assignment() {
    # Reset first: every lane's triple is resolved from scratch, so a lane whose
    # record cannot be read can never inherit its predecessor's values.
    LANE_ASSIGNED_STATE='UNKNOWN'
    LANE_UNKNOWN_CAUSE=''
    LANE_RECORD_TASK_ID=''

    local record text
    record="$(_lane_record "$1")"
    if [ -z "$record" ] || ! text="$(_record_text "$record")"; then
        LANE_UNKNOWN_CAUSE='no-readable-record'
        return 0
    fi

    LANE_RECORD_TASK_ID="$(_record_scalar "$text" task_id)"

    local raw
    raw="$(_record_scalar "$text" state)"
    case "$raw" in
        assigned|in_use)          LANE_ASSIGNED_STATE='ASSIGNED' ;;
        released|seed|registered) LANE_ASSIGNED_STATE='RELEASED' ;;
        quarantined)              LANE_ASSIGNED_STATE='QUARANTINED' ;;
        '')                       LANE_UNKNOWN_CAUSE='unparseable-record' ;;
        *)                        LANE_UNKNOWN_CAUSE="unrecognized-state:$raw" ;;
    esac
    return 0
}

# ── helper: resolve the lane's raw branch (empty string when detached) ────────
# Callers needing a display value substitute "(detached)" for an empty result
# (e.g. the table row); recoverable's PUSHED check needs the raw (possibly
# empty) value so a detached lane never spuriously matches refs/remotes/origin/.
_lane_branch_raw() {
    local dir="$1"
    git -C "$dir" symbolic-ref --short HEAD 2>/dev/null || true
}

# ── backing-task resolution (D6 reuse, lifted from warm-lane-gc.sh) ──────────
# _backing_task_id <dir>
# Prints the numeric task id backing <dir>'s HEAD, or nothing if none can be
# resolved. Never fails under set -e (all git calls guarded with `|| true`).
# attached  — HEAD is on a branch named task/NNNN (purely numeric NNNN).
# detached  — enumerate refs/heads/task/* branches that CONTAIN HEAD; use the
#             id ONLY when exactly one DISTINCT task/NNNN branch matches.
_backing_task_id() {
    local dir="$1"
    local br id
    br="$(git -C "$dir" symbolic-ref --short HEAD 2>/dev/null || true)"
    if [ -n "$br" ]; then
        case "$br" in
            task/*)
                id="${br#task/}"
                case "$id" in
                    ''|*[!0-9]*) return 0 ;;  # non-numeric id — no match
                esac
                printf '%s' "$id"
                ;;
        esac
        return 0  # attached to a non-task (or non-numeric-task) branch — no id
    fi

    # Detached HEAD: resolve via containing task/* branches.
    local -a ids=()
    local ref rid
    while IFS= read -r ref; do
        [ -n "$ref" ] || continue
        rid="${ref#task/}"
        case "$rid" in
            ''|*[!0-9]*) continue ;;  # non-numeric id — skip
        esac
        ids+=("$rid")
    done < <(git -C "$dir" for-each-ref --format='%(refname:short)' --contains HEAD refs/heads/task/* 2>/dev/null || true)

    if [ "${#ids[@]}" -eq 1 ]; then
        printf '%s' "${ids[0]}"
    fi
    return 0
}

# _task_status_raw <id>
# The SINGLE site in this script that invokes the status oracle. Prints the
# whitespace-trimmed RAW status string (e.g. pending / infra-hold / done), or
# nothing when it cannot be resolved. Oracle contract mirrors
# warm-lane-preflight.sh Check 6 / warm-lane-gc.sh _backing_task_terminal
# byte-for-byte: unset STATUS_CMD, empty id, non-zero exit, or empty output
# all yield empty (A3 -- never aborts, never invents a status).
_task_status_raw() {
    local id="$1"
    [ -n "$STATUS_CMD" ] || return 0
    [ -n "$id" ] || return 0
    # `|| true` covers the whole pipeline: under `set -o pipefail` a non-zero
    # oracle exit fails the pipeline even though `tr` itself succeeds.
    "$STATUS_CMD" "$id" 2>/dev/null | tr -d '[:space:]' || true
    return 0
}

# _status_bucket <raw_status>
# The SINGLE definition of the terminal/non-terminal/unknown mapping. Kept
# apart from _task_status_raw so the raw string stays available to callers
# that need full fidelity (the `pin` column) while classification consumers
# share one predicate.
_status_bucket() {
    case "$1" in
        done|cancelled) printf 'terminal' ;;
        '')             printf 'unknown' ;;
        *)              printf 'non-terminal' ;;
    esac
}

# _pin_bucket <pin>
# Buckets a PINNED lane's `pin` column value into the fixed, closed vocabulary
# the aggregate PINNED line reports. The per-lane column keeps full raw
# fidelity; only this rollup bucketizes, and it does so because the buckets are
# the TRIAGE, not a summary:
#   terminal              the holder is done/cancelled -- reclaim now.
#   pending|blocked|      a reservation held by work that is not running; the
#     infra-hold          lane is lost to scheduling, not to a leak.
#   other                 the RESIDUE -- any status outside the buckets above,
#                         and deliberately not a single reading. `in-progress`
#                         here is a probably-crashed agent (running task, no
#                         live consumer), but `deferred`/`review` are
#                         not-running states in `pending`'s family. Triage reads
#                         the per-lane `pin` column, which keeps the raw value
#                         precisely so this rollup never has to guess.
#   unknown               the holder could not be resolved (A3).
#
# `terminal` delegates to _status_bucket so the done|cancelled predicate keeps
# exactly ONE definition in this script. The literal `unknown` is the pin
# column's own sentinel for an unresolvable holder, so it buckets as unknown
# rather than falling through to `other`.
_pin_bucket() {
    local pin="$1"
    case "$pin" in
        ''|unknown) printf 'unknown'; return 0 ;;
    esac
    if [ "$(_status_bucket "$pin")" = "terminal" ]; then
        printf 'terminal'; return 0
    fi
    case "$pin" in
        pending)    printf 'pending' ;;
        infra-hold) printf 'infra-hold' ;;
        blocked)    printf 'blocked' ;;
        *)          printf 'other' ;;
    esac
    return 0
}

# ── recoverable: LANDED | PUSHED | ORPHAN ─────────────────────────────────────
# _recoverable <dir> <branch>
# LANDED <=> HEAD is an ancestor of --main-ref. Else PUSHED <=> HEAD is an
# ancestor of refs/remotes/origin/<branch> (attached branches only -- a
# detached lane, branch=="", is never PUSHED; the merge-base call against a
# nonexistent remote ref fails harmlessly and falls through). Else ORPHAN.
_recoverable() {
    local dir="$1" branch="$2"
    if git -C "$dir" merge-base --is-ancestor HEAD "$MAIN_REF" 2>/dev/null; then
        printf 'LANDED'; return 0
    fi
    if [ -n "$branch" ] && git -C "$dir" merge-base --is-ancestor HEAD "refs/remotes/origin/$branch" 2>/dev/null; then
        printf 'PUSHED'; return 0
    fi
    printf 'ORPHAN'
    return 0
}

# ── plan_sync: does the ref still hold the work the plan says it committed? ───
# The question `recoverable` cannot answer. `recoverable` asks only whether
# HEAD is reachable from main -- which a branch whose tip was CLOBBERED to some
# other task's satisfies exactly as well as a healthy one. So a lane could lose
# every commit its plan recorded and still report a clean row (esc-5866-8: the
# ref kept its NAME, refs/heads/task/5866, while its TIP became task/5632's).
#
# _plan_record <dir>
# The ONLY site in this script that composes a plan path, mirroring
# _lane_record: prints <dir>/.task/plan.json when it exists and is readable,
# and NOTHING otherwise -- so every caller's access is guarded by construction
# and the non-creating guarantee has exactly one place it could be broken.
# Purely existence/readability tests: no `>`-open, no touch, no mkdir.
#
# `[ -f ]` FOLLOWS symlinks, which is what makes the common real-lane shape
# degrade correctly with no special case: .task/plan.json is an absolute symlink
# into dark-factory's task-meta storage, and it dangles until the architect
# writes the plan. Where to find that layout's definition: the runbook's "What a
# lane's `.task/` holds" (docs/notes/warm-lane-audit-runbook.md).
_plan_record() {
    local dir="$1"
    local record="$dir/.task/plan.json"
    [ -f "$record" ] && [ -r "$record" ] || return 0
    printf '%s' "$record"
    return 0
}

# _plan_record_parses <record-text>
# True iff the slurped record is structurally a JSON OBJECT: non-empty, opening
# `{` and closing `}` once surrounding whitespace is stripped.
#
# Deliberately STRUCTURAL, not semantic. A hand-rolled reader cannot validate
# JSON, and pretending otherwise would be worse than not trying: this check is
# calibrated to the corruption mode that actually occurs -- a record truncated
# mid-write by a producer that died -- which never closes its object. Its ONLY
# job is to keep an unparseable record from silently reaching the anchor scan,
# where it would find no anchor and be reported as the innocuous `-` ("nothing
# recorded yet") instead of UNKNOWN ("could not be evaluated"). That is exactly
# the A3/A5 distinction, on a third surface.
_plan_record_parses() {
    local text="$1"
    text="${text#"${text%%[![:space:]]*}"}"
    text="${text%"${text##*[![:space:]]}"}"
    case "$text" in
        '{'*'}') return 0 ;;
    esac
    return 1
}

# _plan_anchor <record-text>
# Prints "<entry_id> <commit>" for the ANCHOR -- the plan-order-LAST entry
# (prerequisites then steps) whose status is done and whose commit is non-empty
# -- or nothing when there is no such entry.
#
# Takes already-slurped TEXT, not a path, exactly as _record_scalar does: the
# record is read ONCE by _read_plan_sync and every value is extracted from that
# one in-memory snapshot, so the verdict and the anchor it names can never
# describe two different instants of a record being rewritten underneath them
# (the property _read_lane_assignment documents at length).
#
# The LAST done entry rather than every done entry, because steps execute in
# order and each commits atop the previous: if the deepest done commit is an
# ancestor of the tip then every earlier one is too. Two git calls per lane,
# which matters for a pool walked unattended or repeatedly. Because
# `prerequisites` precedes `steps` in the emitted document, plain document
# order already yields the required traversal -- no separate array handling.
#
# awk, not jq/python3: this script declares no-jq/no-python3 as a design
# property (see _record_scalar). awk is already used here for the df/du
# arithmetic, so this adds no dependency.
#
# A pending entry's commit is unquoted `null`, and the required quotes below
# read that as empty -- the same property that makes _record_scalar report an
# unassigned task_id as empty.
_plan_anchor() {
    local text="$1"
    printf '%s' "$text" | awk '
        {
            text = $0
            pos = 1
            id = ""; pending_status = ""; pending_id = ""
            anchor_id = ""; anchor_commit = ""
            n = length(text)
            # ONE pass in document order. `pos` walks the ORIGINAL text rather
            # than truncating a remainder, so the character immediately BEFORE
            # a match is always addressable -- which is what makes guard (1)
            # below expressible at all.
            while (pos <= n && match(substr(text, pos), /"(id|status|commit)"[[:space:]]*:[[:space:]]*/)) {
                abs = pos + RSTART - 1          # index of the opening quote
                key = substr(text, abs, RLENGTH)
                sub(/^"/, "", key)
                sub(/".*/, "", key)
                pos = abs + RLENGTH             # advance past the whole token

                # ── Guard (1): the key opening quote must be UN-BACKSLASHED.
                # JSON escapes any inner quote as \", so a bare quote before a
                # key can only be a REAL key. This is not hypothetical: a
                # plan analysis or step description routinely quotes the very
                # keys being parsed (task 5876/#5866 plans do), and without
                # this an escaped \"status\": \"done\", \"commit\": \"...\"
                # inside prose would be adopted as the anchor.
                if (abs > 1 && substr(text, abs - 1, 1) == "\\") { continue }

                # ── Guard (2): the value must be QUOTED. Two jobs. It makes a
                # pending entry -- whose commit the producer writes as
                # unquoted `null` -- read as empty, exactly as _record_scalar
                # treats an unassigned task_id. And it independently defeats
                # the same escaped-prose hazard, since an escaped value opens
                # with \" rather than a bare quote.
                val = ""
                if (substr(text, pos, 1) == "\"") {
                    v = substr(text, pos + 1)
                    q = index(v, "\"")
                    if (q > 0) { val = substr(v, 1, q - 1) }
                }

                if (key == "id") {
                    # A new entry begins; drop any status left unpaired by a
                    # malformed predecessor rather than pairing it across an
                    # entry boundary.
                    id = val
                    pending_status = ""
                } else if (key == "status") {
                    # Pair each status with the commit that FOLLOWS it, and
                    # carry the enclosing entry id for the operator warning.
                    pending_status = val
                    pending_id = id
                } else if (key == "commit") {
                    # Keep the LAST done+commit pair. Document order already
                    # gives the prerequisites-then-steps traversal, because
                    # the producer emits prerequisites before steps -- no
                    # separate array handling is needed.
                    if (pending_status == "done" && val != "") {
                        anchor_id = pending_id
                        anchor_commit = val
                    }
                    pending_status = ""
                }
            }
            if (anchor_commit != "") { printf "%s %s", anchor_id, anchor_commit }
        }' 2>/dev/null || true
    return 0
}

# _read_plan_sync <dir>
# Resolves EVERYTHING this script needs about <dir>'s plan from a SINGLE read,
# and publishes it in three globals -- the same shape, and for the same reason,
# as _read_lane_assignment above:
#
#   PLAN_SYNC_STATE     OK | REWRITTEN | STRANDED | UNKNOWN | -
#   PLAN_SYNC_CAUSE     why the state is UNKNOWN; EMPTY when it is not
#   PLAN_ANCHOR_ID      the anchor entry's id  ('' when there is no anchor)
#   PLAN_ANCHOR_COMMIT  the anchor entry's commit ('' when there is no anchor)
#   PLAN_TASK_ID        the plan's own top-level task_id ('' when absent)
#
# PLAN_TASK_ID is published from the SAME slurped text rather than by a second
# `_plan_task_id <dir>` read, for this function's stated reason: a second read
# is a different INSTANT, and the architect and the implementer both rewrite
# plan.json mid-run, so the two columns could otherwise describe two different
# records side by side in one row. It is a flat top-level scalar, so it is
# extracted with _record_scalar verbatim -- not the anchor scan.
#
# Globals rather than a printed value, because the warning an operator reads
# must name the SAME anchor the verdict was computed from. A second read is a
# DIFFERENT INSTANT: the architect and the implementer both rewrite plan.json
# mid-run, so re-deriving the anchor for the warning could name a step that had
# nothing to do with the verdict beside it.
#
# THE RESOLUTION ORDER IS THE INVARIANT (A6). Each failure mode is caught
# BEFORE the test it would corrupt, so no failure to evaluate can ever be
# reported as evidence of a clobber:
#
#   1. no readable record          -> `-`       (the fresh-lane shape: most of
#                                                the pool, not a failure)
#   2. readable but unparseable    -> UNKNOWN   (unparseable-record)
#   3. parsed, no done entry with
#      a commit                    -> `-`       (nothing recorded yet)
#   4. anchor object ABSENT        -> UNKNOWN   (anchor-object-absent:<sha>)
#   5. anchor IS an ancestor       -> OK
#   6. not an ancestor, but an
#      equivalent PATCH is in HEAD -> REWRITTEN (a routine rebase; benign, and
#                                                the expected steady state)
#   7. not an ancestor, NO
#      equivalent patch in HEAD    -> STRANDED  (the clobber)
#   8. equivalence undecidable     -> UNKNOWN   (equivalence-undecidable:<sha>)
#
# Steps 6/7 are the esc-5876-1 narrowing, and they are the difference between a
# usable detector and an alarm nobody reads. Ancestry alone flagged 36 of 67
# plan-carrying lanes on the live pool, none of which had lost anything: the
# workflow rebases routinely, and a rebase rewrites every recorded sha while
# preserving every patch. Patch-id equivalence -- NOT subject-line
# reappearance, which a `--amend` or a same-message commit forges trivially --
# is what separates the rewrite from the loss.
#
# Step 4 MUST precede steps 5-7 and is why the explicit `cat-file -e` exists:
# `git merge-base --is-ancestor` exits 128 for an absent object and 1 for a
# genuine non-ancestor, so a bare non-zero test conflates "this commit is not
# in this repo" with "the ref was clobbered". Since the entire purpose of the
# column is to ACCUSE a clobber, that conflation would send an operator hunting
# a data-loss incident that never happened. Relying on the 128-vs-1 numeric
# distinction would work but is fragile and opaque; the existence guard states
# the intent in the code.
#
# Resolved against HEAD rather than refs/heads/task/N: HEAD is what a clobbered
# symbolic ref resolves THROUGH, so this reproduces the incident exactly, and
# it keeps the column meaningful on a detached lane where no task/N ref
# applies. Mirrors _recoverable's own use of HEAD.
#
# Every git call is a pure READER guarded with `2>/dev/null`, and every branch
# returns 0, so nothing here can abort the walk under `set -euo pipefail`.
PLAN_SYNC_STATE='-'
PLAN_SYNC_CAUSE=''
PLAN_ANCHOR_ID=''
PLAN_ANCHOR_COMMIT=''
PLAN_TASK_ID=''
_read_plan_sync() {
    # Reset first: every lane is resolved from scratch, so a lane whose record
    # cannot be read can never inherit its predecessor's anchor.
    PLAN_SYNC_STATE='-'
    PLAN_SYNC_CAUSE=''
    PLAN_ANCHOR_ID=''
    PLAN_ANCHOR_COMMIT=''
    PLAN_TASK_ID=''

    local dir="$1"
    local record text anchor

    record="$(_plan_record "$dir")"
    # No plan recorded at all -- no .task/, no plan.json, or the usual dangling
    # .task-meta symlink. The fresh-lane shape, and NOT a failure to evaluate.
    [ -n "$record" ] || return 0

    if ! text="$(_record_text "$record")"; then
        PLAN_SYNC_STATE='UNKNOWN'
        PLAN_SYNC_CAUSE='no-readable-record'
        return 0
    fi
    if ! _plan_record_parses "$text"; then
        PLAN_SYNC_STATE='UNKNOWN'
        PLAN_SYNC_CAUSE='unparseable-record'
        return 0
    fi

    # The lane-identity half, from the same snapshot. Deliberately resolved
    # BEFORE the anchor branches return: a plan that records nothing yet (`-`
    # for plan_sync) still binds the lane to a task, and that binding is
    # exactly what a fresh, wrongly-bound lane would show.
    PLAN_TASK_ID="$(_record_scalar "$text" task_id)"

    anchor="$(_plan_anchor "$text")"
    # Parsed cleanly, but no done entry carries a commit yet: `-`, never
    # UNKNOWN. This is the split A6 exists to hold.
    [ -n "$anchor" ] || return 0
    PLAN_ANCHOR_ID="${anchor%% *}"
    PLAN_ANCHOR_COMMIT="${anchor##* }"

    if ! git -C "$dir" cat-file -e "${PLAN_ANCHOR_COMMIT}^{commit}" 2>/dev/null; then
        PLAN_SYNC_STATE='UNKNOWN'
        # Reported VERBATIM: a mass spike carrying one repeated shape is a
        # distinct signal (an over-aggressive `git gc` across the pool) from a
        # one-off corrupt record, and no other cause looks like that.
        PLAN_SYNC_CAUSE="anchor-object-absent:${PLAN_ANCHOR_COMMIT}"
        return 0
    fi

    if git -C "$dir" merge-base --is-ancestor "$PLAN_ANCHOR_COMMIT" HEAD 2>/dev/null; then
        PLAN_SYNC_STATE='OK'
        return 0
    fi

    # ── Not an ancestor. That is NOT, by itself, evidence of lost work.
    # The lane workflow REBASES routinely (requeue, base refresh), and a rebase
    # rewrites every recorded sha while preserving every patch -- so a
    # non-ancestor anchor is the STEADY STATE of a healthy pool, not a
    # signature. Measured on the live pool at the time this was written: 36 of
    # 67 plan-carrying lanes were non-ancestor and ZERO had lost work.
    #
    # Discriminate on PATCH-ID equivalence, which is exactly what `git cherry`
    # computes. `git cherry <upstream> <head> <limit>` reports each commit in
    # <limit>..<head> prefixed `-` when an equivalent patch is already in
    # <upstream> and `+` when it is not; with <limit> = <anchor>^ the range is
    # the anchor alone, and <upstream> = HEAD asks the one question that matters
    # -- is this patch still on the branch under ANY sha?
    local cherry cherry_first cherry_mark cherry_sha
    cherry="$(git -C "$dir" cherry HEAD "$PLAN_ANCHOR_COMMIT" "${PLAN_ANCHOR_COMMIT}^" 2>/dev/null || true)"
    cherry_first="${cherry%%$'\n'*}"
    cherry_mark="${cherry_first%% *}"
    cherry_sha="${cherry_first#* }"

    # THE OUTPUT MUST NAME THE ANCHOR ITSELF, on exactly one line. Two measured
    # traps make a "leading character" test alone unsafe, and both are answered
    # here rather than by trusting the exit code:
    #   (a) ROOT-COMMIT anchor -- `<anchor>^` does not resolve, so git exits 128
    #       printing nothing (and, when HEAD *is* the anchor's own repo root,
    #       exits 0 printing nothing instead). Either way: no verdict.
    #   (b) MERGE-COMMIT anchor -- `git cherry` SKIPS merges but does not fall
    #       silent: it reports the second-parent side instead. With a
    #       single-commit side branch that is ONE line with a literal leading
    #       `+` naming the SIDE commit, which a leading-character rule would
    #       read as a clobber that never happened.
    # The recorded sha is a PREFIX of the printed one (plans carry 10-char
    # abbreviations as well as full 40-char shas), so the identity test is a
    # prefix match -- and never a `rev-parse`, which A6 keeps off this path.
    if [ "$cherry_first" != "$cherry" ] \
        || [ "$cherry_sha" = "$cherry_first" ] \
        || case "$cherry_sha" in "$PLAN_ANCHOR_COMMIT"*) false ;; *) true ;; esac; then
        PLAN_SYNC_STATE='UNKNOWN'
        PLAN_SYNC_CAUSE="equivalence-undecidable:${PLAN_ANCHOR_COMMIT}"
        return 0
    fi

    case "$cherry_mark" in
        # An equivalent patch IS in HEAD's history: the recorded sha was
        # rewritten by a rebase. Benign, and the expected steady state.
        '-') PLAN_SYNC_STATE='REWRITTEN' ;;
        # No equivalent patch anywhere in HEAD's history: the work the plan
        # records is genuinely absent from the branch. THE clobber (esc-5866-8).
        '+') PLAN_SYNC_STATE='STRANDED' ;;
        # Any other shape is a `git cherry` this code does not understand.
        # A6: never accuse what cannot be evidenced.
        *)   PLAN_SYNC_STATE='UNKNOWN'
             PLAN_SYNC_CAUSE="equivalence-undecidable:${PLAN_ANCHOR_COMMIT}" ;;
    esac
    return 0
}

# _plan_task <backing-id>
# Prints MATCH | MISMATCH | `-` for the lane↔branch BINDING, reading
# PLAN_TASK_ID from the _read_plan_sync call already made for this lane.
#
# A SECOND signature, orthogonal to plan_sync and a separate column for the
# reason live/assigned/pin are three columns: the observed incident kept the
# ref's NAME and clobbered its TIP (plan_sync only), while a lane checked out
# on another task's branch is the converse binding failure (plan_task only).
#
# `-` whenever there is no comparison to make: no readable plan record, a plan
# carrying no task_id, or an empty backing id -- which _backing_task_id already
# returns for a detached HEAD, a non-`task/` branch and a non-numeric id alike,
# so no new branch parsing is added here. A comparison with no left-hand side
# is NOT a mismatch, and reporting one would accuse every detached lane in the
# pool (the A6 discipline, on the binding surface).
#
# Compared as STRINGS with no normalization: plan.json stores task_id quoted
# (`"task_id": "5876"`) and the branch yields a digit run, and stripping
# leading zeros would make "05876" silently equal 5876 -- a difference worth
# reporting, not erasing.
_plan_task() {
    local backing_id="$1"
    if [ -z "$PLAN_TASK_ID" ] || [ -z "$backing_id" ]; then
        printf '%s' '-'
        return 0
    fi
    if [ "$PLAN_TASK_ID" = "$backing_id" ]; then
        printf 'MATCH'
    else
        printf 'MISMATCH'
    fi
    return 0
}

# ── helper: name/path matches a glob pattern ──────────────────────────────────
# _matches_glob <value> <comma-separated-globs>
# Lifted verbatim from warm-lane-gc.sh's identically-named helper.
_matches_glob() {
    local value="$1" g
    local -a globs=()
    # Split with read: an unquoted $globs would also pathname-expand each glob
    # against the caller's CWD (tests/infra/test_warm_lane_audit.sh Block U).
    IFS=, read -r -a globs <<< "$2"
    for g in "${globs[@]+"${globs[@]}"}"; do
        # shellcheck disable=SC2254
        case "$value" in
            $g) return 0 ;;
        esac
    done
    return 1
}

# ── dirty-state: clean | residue-only | wip ───────────────────────────────────
# _dirty_state <dir>
# git status --porcelain --untracked-files=no (reuse gc.sh's _is_reclaimable
# dirty predicate verbatim: --untracked-files=no excludes untracked artifacts
# like target/, so only uncommitted changes to TRACKED files are considered).
# Empty -> clean. Non-empty AND every changed path matches RESIDUE_GLOB
# (default data/queue/*.db*, the §2/D1 write_queue.db residue) -> residue-only.
# Any non-residue path -> wip (genuine unrecoverable WIP). A `git status`
# failure degrades fail-closed to wip (never mistakenly reclaimable).
_dirty_state() {
    local dir="$1"
    local status_out
    status_out="$(git -C "$dir" status --porcelain --untracked-files=no 2>/dev/null)" || { printf 'wip'; return 0; }
    [ -n "$status_out" ] || { printf 'clean'; return 0; }

    local line path
    while IFS= read -r line; do
        [ -n "$line" ] || continue
        # Porcelain v1 short format: "XY path" (renames/copies: "XY orig -> new"
        # -- use the new path). Strip the 2-char status code + separating space.
        path="${line:3}"
        case "$path" in
            *' -> '*) path="${path#*' -> '}" ;;
        esac
        if ! _matches_glob "$path" "$RESIDUE_GLOB"; then
            printf 'wip'
            return 0
        fi
    done <<< "$status_out"

    printf 'residue-only'
    return 0
}

# ── age_min: whole minutes since <dir>'s mtime ────────────────────────────────
# _age_min <dir>
# floor((now - mtime(dir)) / 60), via lib_portable.sh's portable_mtime. A
# missing/unreadable dir degrades to 0 (never stale) rather than aborting.
_age_min() {
    local dir="$1"
    local mtime now
    mtime="$(portable_mtime "$dir" 2>/dev/null)" || { printf '0'; return 0; }
    now="$(date +%s)"
    printf '%d' $(( (now - mtime) / 60 ))
}

# ── divergent_bytes: measured (real du), never a frozen constant (DD3/G6/D8) ─
# _divergent_bytes <dir>
# `du -sB1 <dir>/target`, in raw bytes (0 when target/ is absent). A du
# failure or unparseable output degrades this figure to 0 with a stderr
# note -- fail-open, this script must never abort (PRD §9.5 inv.12).
#
# Callers floor this to GiB for the per-lane row. The pool-wide HEADROOM
# total is accumulated from these RAW bytes and floored exactly ONCE at
# emission time (sum-then-floor) -- summing already-floored per-lane GiB
# values (floor-then-sum) would systematically undercount: e.g. four lanes
# each holding ~0.9 GiB would each floor to 0 individually and sum to a
# false divergent_gib=0, silently hiding ~3.6 real GiB (performance_accuracy
# fix).
_divergent_bytes() {
    local dir="$1"
    local target="$dir/target"
    [ -e "$target" ] || { printf '0'; return 0; }

    local du_out bytes
    du_out="$(du -sB1 "$target" 2>/dev/null)" || {
        warn "du failed for $target; divergent size degraded to 0"
        printf '0'
        return 0
    }
    bytes="$(printf '%s\n' "$du_out" | awk '{print $1}')"
    if ! printf '%s\n' "$bytes" | grep -qE '^[0-9]+$'; then
        warn "du reported non-integer size for $target; divergent size degraded to 0"
        printf '0'
        return 0
    fi
    printf '%d' "$bytes"
}

# ── classification (monotonically refined across the walk's build-out) ───────
# _classify live assigned_state status recoverable dirty age_min
#
# The rank is LIVE > PINNED > QUARANTINED > (RECLAIMABLE | LEAKED |
# PRESERVED-OK), which is the HEADROOM occupancy partition's order exactly: the
# first three arms are one-for-one the partition's three occupied buckets, and
# the FREE ladder is one-for-one its residue. That correspondence is the point,
# not a coincidence -- a lane counted `quarantined=` on the summary line while
# its own row read `LEAKED` would be the report contradicting itself.
#
# PINNED and QUARANTINED both rank above the whole FREE ladder, which is what
# keeps such a lane out of `leaked=` even when it satisfies the LEAKED predicate
# exactly. The reason is the same for both, and it is about RECLAIM: a
# reservation the pool still holds is a scheduling problem, and a quarantine is
# state the pool deliberately withheld for inspection -- reporting either as a
# leak would invite reclaiming state that a consumer may return to, or that an
# operator is not finished with. (Runbook: "Classification".)
_classify() {
    local live="$1" assigned_state="$2" status="$3" recoverable="$4" dirty="$5" age_min="$6"
    if [ "$live" = "LIVE" ]; then
        printf 'LIVE'; return 0
    fi
    if [ "$assigned_state" = "ASSIGNED" ]; then
        printf 'PINNED'; return 0
    fi
    if [ "$assigned_state" = "QUARANTINED" ]; then
        printf 'QUARANTINED'; return 0
    fi
    # Idle lane that is neither reserved nor withheld.
    if [ "$status" = "terminal" ] || [ "$recoverable" = "LANDED" ] || [ "$recoverable" = "PUSHED" ] || [ "$dirty" = "residue-only" ]; then
        printf 'RECLAIMABLE'; return 0
    fi
    # LEAKED (A4: stale is always the age_min >= STALE_AGE_MIN relation vs the
    # declared knob, never an inline literal). recoverable==ORPHAN is, by
    # _recoverable's construction (HEAD is not an ancestor of MAIN_REF),
    # always "ahead-of-main" in the PRD's sense, so the "(genuine-WIP ∨
    # ahead-of-main)" disjunct is satisfied automatically here.
    if [ "$status" = "non-terminal" ] && [ "$recoverable" = "ORPHAN" ] && [ "$age_min" -ge "$STALE_AGE_MIN" ]; then
        printf 'LEAKED'; return 0
    fi
    printf 'PRESERVED-OK'
}

# ── leak-unknown suspect (A3 observability) ───────────────────────────────────
# _is_leak_unknown_suspect status recoverable age_min
# Mirrors _classify's LEAKED predicate exactly, substituting status=="unknown"
# for status=="non-terminal": true iff the ONLY reason an idle lane isn't
# classified LEAKED is that its backing-task status could not be resolved.
# Never changes the reported classification -- PRESERVED-OK remains A3's
# conservative default -- this purely flags the ambiguity (stderr warning +
# HEADROOM leak_unknown count) so "no leaks" stays distinguishable from
# "leaks could not be evaluated" (an unresolvable status must never silently
# zero the headline leaked metric).
_is_leak_unknown_suspect() {
    local status="$1" recoverable="$2" age_min="$3"
    [ "$status" = "unknown" ] && [ "$recoverable" = "ORPHAN" ] && [ "$age_min" -ge "$STALE_AGE_MIN" ]
}

# ── minimal JSON string escaping (backslash, double-quote, control chars) ────
# _json_escape <string>
# Only lane/branch are free-form (every other column is a fixed enum or
# integer); this covers the characters that would otherwise break the emitted
# JSON.
_json_escape() {
    local s="$1"
    s="${s//\\/\\\\}"
    s="${s//\"/\\\"}"
    s="${s//$'\n'/\\n}"
    s="${s//$'\t'/\\t}"
    printf '%s' "$s"
}

# ── resident walk ──────────────────────────────────────────────────────────────
# HEADROOM's occupancy figures are an ORDERED, mutually exclusive PARTITION of
# the resident set -- live > pinned > quarantined > free, mirroring the
# classification rank -- so `resident = live + pinned + quarantined + free`
# holds by construction rather than by coincidence. That identity is the whole
# point: under the old accounting `free` was `resident - live`, so every lane
# the pool had reserved but nothing was running against was counted as
# available capacity (the 2026-07-22 misread). `free` is now the partition
# RESIDUE -- neither live, nor reserved, nor withheld -- and nothing else.
#
# ASSIGNED_COUNT and STATE_UNKNOWN_COUNT are CROSS-CUTS, not partition members:
# they may overlap any bucket (an ASSIGNED lane is live or pinned; an idle
# UNKNOWN-state lane falls to free, a live one is counted live) and must never
# be added into the identity.
RESIDENT=0
LIVE_COUNT=0
PINNED_COUNT=0
QUARANTINED_COUNT=0
FREE_COUNT=0
ASSIGNED_COUNT=0
STATE_UNKNOWN_COUNT=0
# The three plan_sync counters are CROSS-CUTS TOO, for the same reason and with
# the same prohibition: ref integrity is orthogonal to occupancy, so a stranded
# lane is simultaneously live, pinned, quarantined or free, and adding any of
# these into `resident = live + pinned + quarantined + free` would break the
# identity outright. They are three counters rather than one because an
# operator acts on them differently:
#   PLAN_STRANDED_COUNT   investigate (and escalate) -- work is off the branch
#   PLAN_UNKNOWN_COUNT    the read failed; a mass spike is its own signal
#   PLAN_REWRITTEN_COUNT  do NOTHING. Routine rebases, the pool's own steady
#                         state, counted ONLY so the stranded figure is
#                         readable in proportion to it rather than in a vacuum.
# Every one of them is incremented from the RESOLVED column value, never from a
# re-evaluated predicate, so a counter can never drift out of sync with the rows
# it summarizes -- the discipline _pin_bucket already follows.
PLAN_STRANDED_COUNT=0
PLAN_UNKNOWN_COUNT=0
PLAN_REWRITTEN_COUNT=0
# The binding cross-cut, under the same prohibition for the same reason.
PLAN_MISMATCH_COUNT=0
# The PINNED breakdown's six buckets (see _pin_bucket). They partition
# PINNED_COUNT exactly -- every pinned lane increments exactly one -- and are
# emitted unconditionally, zeros included, so "no pins" is a readable value
# rather than an absent line.
PIN_PENDING_COUNT=0
PIN_INFRA_HOLD_COUNT=0
PIN_BLOCKED_COUNT=0
PIN_TERMINAL_COUNT=0
PIN_OTHER_COUNT=0
PIN_UNKNOWN_COUNT=0
RECLAIMABLE_COUNT=0
LEAKED_COUNT=0
LEAK_UNKNOWN_COUNT=0
DIVERGENT_TOTAL_BYTES=0
TABLE_OUT=""
JSON_LANE_OBJS=()

# ── A5 observability, at DIRECTORY scope ──────────────────────────────────────
# Resolved ONCE, before the walk: does the state dir exist at all? When it does
# not -- the shape of every pool until dark-factory's LaneLifecycle has written
# its first record, and the shape a first rollout hits -- EVERY resident
# resolves `no-readable-record`, and a per-lane line for each would bury the
# per-lane naming that cause vocabulary exists for: 56 identical warnings say
# "the feature is not deployed here", while the genuinely interesting signal is
# ONE lane's record missing while its neighbours' are present. So the absent-dir
# case warns once, naming the dir, and the per-lane warnings are reserved for a
# dir that IS there. state_unknown accounting is untouched -- still per lane.
#
# The single warning is emitted LAZILY, on the first lane that would have warned
# rather than here, so a mount with no lanes at all (resident=0, nothing to say
# anything about) stays silent.
STATE_DIR_PRESENT=0
if [ -n "$STATE_DIR" ] && [ -d "$STATE_DIR" ]; then
    STATE_DIR_PRESENT=1
fi
STATE_DIR_ABSENT_WARNED=0
FIRST_GIT_LANE=""

# A nonexistent/empty --mount is NOT an error (advisory-only script): the walk
# below simply visits nothing and resident stays 0.
if [ -n "$MOUNT" ] && [ -d "$MOUNT" ]; then
    for entry in "$MOUNT"/*/; do
        entry="${entry%/}"
        [ -d "$entry" ] || continue
        name="$(basename "$entry")"
        _is_git_worktree "$entry" || continue

        # First resident git worktree: the default repo for the pool-wide stash
        # query below (refs/stash is shared, so any one lane answers for all).
        [ -n "$FIRST_GIT_LANE" ] || FIRST_GIT_LANE="$entry"

        RESIDENT=$((RESIDENT + 1))
        role="$(_lane_role "$name")"

        live="$(_probe_live "$MOUNT/$name.lock")"

        # Independent of `live`: the pool's own reservation truth (A5). ONE read
        # publishes the state, its UNKNOWN cause, and the record's task_id, so
        # all three describe the same instant of the same record.
        _read_lane_assignment "$name"
        assigned_state="$LANE_ASSIGNED_STATE"

        # The four-way partition (see the counter block above). The if/elif
        # chain IS the exclusivity proof -- exactly one bucket is incremented
        # per resident, so the identity cannot drift out of true.
        if [ "$live" = "LIVE" ]; then
            LIVE_COUNT=$((LIVE_COUNT + 1))
        elif [ "$assigned_state" = "ASSIGNED" ]; then
            PINNED_COUNT=$((PINNED_COUNT + 1))
        elif [ "$assigned_state" = "QUARANTINED" ]; then
            QUARANTINED_COUNT=$((QUARANTINED_COUNT + 1))
        else
            FREE_COUNT=$((FREE_COUNT + 1))
        fi

        # Cross-cuts (may overlap the partition; never part of the identity).
        if [ "$assigned_state" = "ASSIGNED" ]; then
            ASSIGNED_COUNT=$((ASSIGNED_COUNT + 1))
        fi
        if [ "$assigned_state" = "UNKNOWN" ]; then
            STATE_UNKNOWN_COUNT=$((STATE_UNKNOWN_COUNT + 1))
            # A5 observability, mirroring A3's leak_unknown warning: the lane is
            # named here so "no pins" stays distinguishable from "pins could not
            # be evaluated". Two things are REPORTED rather than assumed. The
            # CAUSE, because naming a single one would send triage after a
            # missing file that is often sitting right there (see
            # _read_lane_assignment). And the bucket the lane was actually
            # counted in, read off the partition above rather than asserted: an
            # UNKNOWN lane that is LIVE lands in `live`, so a fixed "counted
            # free" would contradict the very HEADROOM line it points at.
            if [ "$live" = "LIVE" ]; then
                unknown_accounting='counted live'
            else
                unknown_accounting='counted free (conservative)'
            fi
            if [ "$STATE_DIR_PRESENT" -eq 1 ]; then
                warn "lane=$name: assignment state unknown ($LANE_UNKNOWN_CAUSE) at ${STATE_DIR:-<unset>}/$name.json; ${unknown_accounting}. See HEADROOM state_unknown."
            elif [ "$STATE_DIR_ABSENT_WARNED" -eq 0 ]; then
                # Whole-directory absence: ONE warning for the dir, not one per
                # lane. No accounting clause -- it differs per lane, and the
                # claim that holds for all of them is the one made here.
                STATE_DIR_ABSENT_WARNED=1
                warn "state dir ${STATE_DIR:-<unset>} does not exist: every lane reports assignment state unknown (no-readable-record) and none is counted pinned, quarantined or assigned. See HEADROOM state_unknown."
            fi
        fi

        raw_branch="$(_lane_branch_raw "$entry")"
        branch="${raw_branch:-(detached)}"

        # Resolve the backing task's raw status ONCE, then bucket it. The raw
        # value is kept because the `pin` column needs full fidelity while
        # `status` needs only the terminal/non-terminal/unknown bucket.
        backing_id="$(_backing_task_id "$entry")"
        backing_raw="$(_task_status_raw "$backing_id")"
        status="$(_status_bucket "$backing_raw")"

        # pin: WHO holds a reserved-but-idle lane, and in what state. Only a
        # lane that is both ASSIGNED and not LIVE is pinned -- a live lane is
        # in use, and a released lane is not reserved at all.
        pin='-'
        if [ "$assigned_state" = "ASSIGNED" ] && [ "$live" != "LIVE" ]; then
            # WHO holds the reservation. The record's task_id is authoritative
            # when present -- a lane's branch name can be stale (or absent, on a
            # detached HEAD), whereas the reservation record is written by
            # whoever made the reservation. Falls back to the branch-derived id
            # when the record carries no usable id, notably `"task_id": null`,
            # which _record_scalar reports as empty because it requires a quoted
            # value. Both halves come from reads already done above, so nothing
            # here re-opens the record or re-walks the refs.
            pin_id="${LANE_RECORD_TASK_ID:-$backing_id}"
            if [ "$pin_id" = "$backing_id" ]; then
                pin_raw="$backing_raw"   # same task -- don't ask the oracle twice
            else
                pin_raw="$(_task_status_raw "$pin_id")"
            fi
            pin="${pin_raw:-unknown}"
        fi

        recoverable="$(_recoverable "$entry" "$raw_branch")"
        dirty="$(_dirty_state "$entry")"
        # Ref integrity, orthogonal to occupancy and to `recoverable`: does the
        # lane's HEAD still descend from the last commit its plan records? ONE
        # read publishes the verdict, its UNKNOWN cause, and the anchor -- NOT
        # a command substitution, which would run in a subshell and discard the
        # globals (same call convention as _read_lane_assignment above).
        _read_plan_sync "$entry"
        plan_sync="$PLAN_SYNC_STATE"
        # Keyed off the RESOLVED column value, never a re-evaluated predicate,
        # so the counters can never disagree with the rows above them. OK and
        # `-` are counted by nothing: they are the healthy and the
        # nothing-recorded-yet cases, and a counter for each would say nothing
        # the resident total does not.
        case "$plan_sync" in
            STRANDED)  PLAN_STRANDED_COUNT=$((PLAN_STRANDED_COUNT + 1)) ;;
            UNKNOWN)   PLAN_UNKNOWN_COUNT=$((PLAN_UNKNOWN_COUNT + 1)) ;;
            REWRITTEN) PLAN_REWRITTEN_COUNT=$((PLAN_REWRITTEN_COUNT + 1)) ;;
        esac
        # The binding half, from the SAME read (PLAN_TASK_ID) and the
        # backing_id already resolved above -- neither is re-derived.
        # Per-lane observability, in A3/A5's shape (`lane=<name>: <finding>.
        # See HEADROOM <field>.`), so a count is never the only trace of a
        # finding. Deliberately asymmetric:
        #   STRANDED  warns -- work the plan records is off the branch.
        #   UNKNOWN   warns, naming WHICH cause fired, so a mass spike carrying
        #             one repeated shape (an over-aggressive pool-wide `git gc`)
        #             stays distinguishable from a one-off corrupt record.
        #   REWRITTEN is COUNTER-ONLY. It is the expected steady state of a
        #             pool whose workflow rebases, and warning on it would bury
        #             the stranded lane under its own background noise -- 36
        #             per-run alarms about lanes that lost nothing, measured
        #             (esc-5876-1). The counter carries it instead.
        #   OK / `-`  say nothing.
        case "$plan_sync" in
            STRANDED)
                warn "lane=$name: plan_sync=STRANDED -- HEAD does not descend from the last recorded done step (${PLAN_ANCHOR_ID:-<unknown-entry>} @ ${PLAN_ANCHOR_COMMIT}), and no equivalent patch is in HEAD's history, so that work is not on this branch. DO NOT auto-repair the ref: recovery requires knowing which dangling commits belong to which task, and a wrong reflog-based repoint destroys the evidence the root-cause depends on (task 5876 / esc-5866-8). Investigate and escalate. See HEADROOM plan_stranded." ;;
            UNKNOWN)
                # The wording avoids the token an operator greps for when
                # triaging the OTHER verdict: this line reaches no verdict and
                # implies none, so it must not surface in that search at all.
                warn "lane=$name: plan_sync=UNKNOWN (${PLAN_SYNC_CAUSE:-unspecified-cause}) -- the plan record could not be evaluated; no verdict was reached and none is implied. See HEADROOM plan_unknown." ;;
        esac

        plan_task="$(_plan_task "$backing_id")"
        [ "$plan_task" != "MISMATCH" ] || PLAN_MISMATCH_COUNT=$((PLAN_MISMATCH_COUNT + 1))
        divergent_bytes="$(_divergent_bytes "$entry")"
        divergent_gib=$(( divergent_bytes / 1073741824 ))
        age_min="$(_age_min "$entry")"
        DIVERGENT_TOTAL_BYTES=$((DIVERGENT_TOTAL_BYTES + divergent_bytes))

        classification="$(_classify "$live" "$assigned_state" "$status" "$recoverable" "$dirty" "$age_min")"
        case "$classification" in
            RECLAIMABLE) RECLAIMABLE_COUNT=$((RECLAIMABLE_COUNT + 1)) ;;
            LEAKED) LEAKED_COUNT=$((LEAKED_COUNT + 1)) ;;
            PINNED)
                # Keyed off the CLASSIFICATION, not the raw predicate, so the
                # breakdown can never drift out of sync with PINNED_COUNT.
                case "$(_pin_bucket "$pin")" in
                    pending)    PIN_PENDING_COUNT=$((PIN_PENDING_COUNT + 1)) ;;
                    infra-hold) PIN_INFRA_HOLD_COUNT=$((PIN_INFRA_HOLD_COUNT + 1)) ;;
                    blocked)    PIN_BLOCKED_COUNT=$((PIN_BLOCKED_COUNT + 1)) ;;
                    terminal)   PIN_TERMINAL_COUNT=$((PIN_TERMINAL_COUNT + 1)) ;;
                    unknown)    PIN_UNKNOWN_COUNT=$((PIN_UNKNOWN_COUNT + 1)) ;;
                    *)          PIN_OTHER_COUNT=$((PIN_OTHER_COUNT + 1)) ;;
                esac
                ;;
        esac

        # A3 observability: surface (never reclassify) a lane whose LEAKED
        # verdict is suppressed solely because its status is unknown.
        if [ "$classification" = "PRESERVED-OK" ] && _is_leak_unknown_suspect "$status" "$recoverable" "$age_min"; then
            LEAK_UNKNOWN_COUNT=$((LEAK_UNKNOWN_COUNT + 1))
            warn "lane=$name: backing-task status unknown -- cannot confirm LEAKED (would classify LEAKED if status resolved non-terminal); reported PRESERVED-OK. See HEADROOM leak_unknown."
        fi

        # plan_sync is APPENDED after classification, never interposed, so a
        # consumer matching the existing field order keeps working.
        TABLE_OUT="${TABLE_OUT}lane=${name} role=${role} live=${live} assigned=${assigned_state} pin=${pin} branch=${branch} status=${status} recoverable=${recoverable} dirty=${dirty} divergent_gib=${divergent_gib} age_min=${age_min} classification=${classification} plan_sync=${plan_sync} plan_task=${plan_task}
"
        JSON_LANE_OBJS+=("{\"lane\":\"$(_json_escape "$name")\",\"role\":\"${role}\",\"live\":\"${live}\",\"assigned\":\"${assigned_state}\",\"pin\":\"$(_json_escape "$pin")\",\"branch\":\"$(_json_escape "$branch")\",\"status\":\"${status}\",\"recoverable\":\"${recoverable}\",\"dirty\":\"${dirty}\",\"divergent_gib\":${divergent_gib},\"age_min\":${age_min},\"classification\":\"${classification}\",\"plan_sync\":\"${plan_sync}\",\"plan_task\":\"${plan_task}\"}")
    done
fi

# Floor the pool-wide divergent total ONCE from the raw summed bytes
# (sum-then-floor) -- never from a sum of already-floored per-lane GiB
# values (see _divergent_bytes).
DIVERGENT_TOTAL_GIB=$((DIVERGENT_TOTAL_BYTES / 1073741824))

# ── free_gib / budget_gib: measured via the stubbable df seam (DD3/G6/D8) ────
# A df failure or unparseable output degrades both figures to 0 with a stderr
# note (fail-open -- this script must never abort; PRD §9.5 inv.12). Skipped
# (stays 0) for a nonexistent/empty --mount, mirroring the resident walk's
# own guard.
FREE_GIB=0
BUDGET_GIB=0
if [ -n "$MOUNT" ] && [ -d "$MOUNT" ]; then
    df_out="$("$DF" -B1 --output=avail -- "$MOUNT" 2>/dev/null)" || df_out=""
    avail_bytes="$(printf '%s\n' "$df_out" | tail -n +2 | head -n 1 | awk '{print $1}')"
    if printf '%s\n' "$avail_bytes" | grep -qE '^[0-9]+$'; then
        FREE_GIB=$((avail_bytes / 1073741824))
        BUDGET_GIB="$(awk -v f="$FREE_GIB" -v s="$SAFETY" 'BEGIN{printf "%d", (f/s)}')"
    else
        warn "df ($DF) failed or returned unparseable avail bytes for mount '$MOUNT'; free_gib/budget_gib degraded to 0."
    fi
fi

# ── stash_entries: the shared stash stack (task 5981) ────────────────────────
# WHY THIS FIELD EXISTS: it is the BACKSTOP that makes a disarmed guard visible.
# hooks/reference-transaction refuses a `git stash push`, but Claude Code's
# worktree feature clobbers the shared core.hooksPath on every worktree enter
# (CLAUDE.md "Landing on main"), so that guard can silently go dark — and then a
# rising stash_entries is the only signal left. refs/stash is ONE ref in the
# shared common git dir (only HEAD, refs/worktree/*, refs/bisect/* and
# refs/rewritten/* are per-worktree), so this figure is HOST-SCOPED, one query
# answers for the whole pool, and it is a CROSS-CUT never added into the
# resident partition.
#
# NON-GATING BY DESIGN, like every other figure here: a non-empty stack is
# host-scoped and does not self-drain, so a per-task requeue would spin the
# whole fleet on a warning nobody reads. (dark-factory learned this in the
# adjacent subsystem: merge_gates.py halts the whole merge queue on
# 'stash_failed' rather than bouncing N tasks one at a time.)
#
# STASH_UNKNOWN_CAUSE: no-repo-resolved | not-a-git-worktree | stash-list-failed:exit=<rc>
STASH_ENTRIES=0
STASH_UNKNOWN_CAUSE=""
STASH_TEXT_LINES=()
STASH_JSON_OBJS=()
_stash_repo="$STASH_REPO"
[ -n "$_stash_repo" ] || _stash_repo="$FIRST_GIT_LANE"
_stash_out=""
if [ -z "$_stash_repo" ]; then
    STASH_UNKNOWN_CAUSE="no-repo-resolved"
elif ! _is_git_worktree "$_stash_repo"; then
    STASH_UNKNOWN_CAUSE="not-a-git-worktree"
else
    # ONE query, US-separated (\x1f) so a message containing spaces or colons
    # cannot corrupt the split. git's stderr is discarded, not merged: a
    # success-path warning ("ignoring broken ref") would otherwise be parsed as
    # an entry. A failed query is a cause, never an empty stack.
    _stash_rc=0
    _stash_out="$(git -C "$_stash_repo" stash list --format='%gd%x1f%gs' 2>/dev/null)" || _stash_rc=$?
    [ "$_stash_rc" -eq 0 ] || STASH_UNKNOWN_CAUSE="stash-list-failed:exit=$_stash_rc"
fi
if [ -z "$STASH_UNKNOWN_CAUSE" ]; then
    while IFS= read -r _sline; do
        [ -n "$_sline" ] || continue
        _sref="${_sline%%$'\x1f'*}"
        _ssubj="${_sline#*$'\x1f'}"
        # git writes "On <branch>: <msg>" for `stash push -m` (capital O) and
        # "WIP on <branch>: <sha> <subject>" for a bare push. Strip that prefix,
        # then split at the FIRST ": ". A shape that does not match degrades to
        # branch=- with the RAW subject as the message — never guessed, never
        # dropped.
        _sbranch="-"
        _smsg="$_ssubj"
        _srest=""
        case "$_ssubj" in
            "WIP on "*) _srest="${_ssubj#WIP on }" ;;
            "On "*)     _srest="${_ssubj#On }" ;;
            "on "*)     _srest="${_ssubj#on }" ;;
        esac
        case "$_srest" in
            *": "*)
                _sbranch="${_srest%%: *}"
                _smsg="${_srest#*: }"
                ;;
        esac
        # One output line per entry: flatten any newline/tab defensively (git
        # already collapses them in a reflog subject, but the text contract is
        # ours to keep, not git's to happen to satisfy).
        _smsg="${_smsg//$'\n'/ }"; _smsg="${_smsg//$'\t'/ }"
        _sbranch="${_sbranch//$'\n'/ }"; _sbranch="${_sbranch//$'\t'/ }"
        STASH_ENTRIES=$((STASH_ENTRIES + 1))
        STASH_TEXT_LINES+=("STASH entry ref=$_sref branch=$_sbranch message=$_smsg")
        STASH_JSON_OBJS+=("{\"ref\":\"$(_json_escape "$_sref")\",\"branch\":\"$(_json_escape "$_sbranch")\",\"message\":\"$(_json_escape "$_smsg")\"}")
    done <<STASH_EOF
$_stash_out
STASH_EOF
fi
STASH_UNKNOWN=0
if [ -n "$STASH_UNKNOWN_CAUSE" ]; then
    STASH_UNKNOWN=1
    warn "shared stash stack could not be measured ($STASH_UNKNOWN_CAUSE) at repo '${_stash_repo:-<none>}'; stash_entries reported 0 with stash_unknown=1 -- an unmeasured stack, not an empty one. REIFY_WARM_LANE_AUDIT_STASH_REPO selects the repo queried. See HEADROOM stash_unknown."
fi

# ── emit: table (default) or json ─────────────────────────────────────────────
# The machine report goes to stdout; all diagnostics above went to stderr
# (unchanged stdout-contract convention, mirroring warm-lane-disk-guard.sh).
if [ "$FORMAT" = "json" ]; then
    lanes_json=""
    if [ "${#JSON_LANE_OBJS[@]}" -gt 0 ]; then
        IFS=,
        lanes_json="${JSON_LANE_OBJS[*]}"
        unset IFS
    fi
    # pinned_by_status sits ALONGSIDE headroom rather than inside it, and
    # carries only the six buckets: their total is headroom.pinned, so
    # repeating it here would be a second copy of a number that must agree.
    # The plan_* counters land after budget_gib here too -- the same append
    # position as the table's HEADROOM line -- so the two emitters stay
    # structurally parallel and a future field has one obvious place in each.
    # `plan_sync` is a fixed enum (OK|REWRITTEN|STRANDED|UNKNOWN|-) so it needs
    # no _json_escape, consistent with the other enum columns; only the
    # free-form lane/branch/pin values are escaped.
    # stash_stack sits ALONGSIDE headroom/pinned_by_status, not nested inside
    # headroom, and carries NO count of its own: the total lives in exactly one
    # place (headroom.stash_entries), for the same reason pinned_by_status omits
    # its total.
    stash_json=""
    if [ "${#STASH_JSON_OBJS[@]}" -gt 0 ]; then
        IFS=,
        stash_json="${STASH_JSON_OBJS[*]}"
        unset IFS
    fi
    printf '{"lanes":[%s],"headroom":{"resident":%d,"live":%d,"pinned":%d,"quarantined":%d,"free":%d,"assigned":%d,"state_unknown":%d,"reclaimable":%d,"leaked":%d,"leak_unknown":%d,"divergent_gib":%d,"free_gib":%d,"budget_gib":%d,"plan_stranded":%d,"plan_unknown":%d,"plan_rewritten":%d,"plan_mismatch":%d,"stash_entries":%d,"stash_unknown":%d},"pinned_by_status":{"pending":%d,"infra-hold":%d,"blocked":%d,"terminal":%d,"other":%d,"unknown":%d},"stash_stack":[%s]}\n' \
        "$lanes_json" "$RESIDENT" "$LIVE_COUNT" "$PINNED_COUNT" "$QUARANTINED_COUNT" "$FREE_COUNT" "$ASSIGNED_COUNT" "$STATE_UNKNOWN_COUNT" "$RECLAIMABLE_COUNT" "$LEAKED_COUNT" "$LEAK_UNKNOWN_COUNT" "$DIVERGENT_TOTAL_GIB" "$FREE_GIB" "$BUDGET_GIB" "$PLAN_STRANDED_COUNT" "$PLAN_UNKNOWN_COUNT" "$PLAN_REWRITTEN_COUNT" "$PLAN_MISMATCH_COUNT" "$STASH_ENTRIES" "$STASH_UNKNOWN" \
        "$PIN_PENDING_COUNT" "$PIN_INFRA_HOLD_COUNT" "$PIN_BLOCKED_COUNT" "$PIN_TERMINAL_COUNT" "$PIN_OTHER_COUNT" "$PIN_UNKNOWN_COUNT" "$stash_json"
else
    printf '%s' "$TABLE_OUT"
    # The plan_* cross-cuts are APPENDED after budget_gib, leaving every
    # existing field's position untouched, so a consumer matching a prefix or a
    # fixed field order keeps working (the runbook's append-never-interpose
    # convention).
    printf 'HEADROOM resident=%d live=%d pinned=%d quarantined=%d free=%d assigned=%d state_unknown=%d reclaimable=%d leaked=%d leak_unknown=%d divergent_gib=%d free_gib=%d budget_gib=%d plan_stranded=%d plan_unknown=%d plan_rewritten=%d plan_mismatch=%d stash_entries=%d stash_unknown=%d\n' \
        "$RESIDENT" "$LIVE_COUNT" "$PINNED_COUNT" "$QUARANTINED_COUNT" "$FREE_COUNT" "$ASSIGNED_COUNT" "$STATE_UNKNOWN_COUNT" "$RECLAIMABLE_COUNT" "$LEAKED_COUNT" "$LEAK_UNKNOWN_COUNT" "$DIVERGENT_TOTAL_GIB" "$FREE_GIB" "$BUDGET_GIB" "$PLAN_STRANDED_COUNT" "$PLAN_UNKNOWN_COUNT" "$PLAN_REWRITTEN_COUNT" "$PLAN_MISMATCH_COUNT" "$STASH_ENTRIES" "$STASH_UNKNOWN"
    # Always emitted, zeros included: a stable grep shape means "no pins" reads
    # as a value an operator can see, never as an absent line.
    printf 'PINNED total=%d pending=%d infra-hold=%d blocked=%d terminal=%d other=%d unknown=%d\n' \
        "$PINNED_COUNT" "$PIN_PENDING_COUNT" "$PIN_INFRA_HOLD_COUNT" "$PIN_BLOCKED_COUNT" "$PIN_TERMINAL_COUNT" "$PIN_OTHER_COUNT" "$PIN_UNKNOWN_COUNT"
    # Same always-emitted, zeros-included rule: an empty shared stack must read
    # as a value an operator can see, never as an absent line -- and `unknown=`
    # keeps an unmeasured one from reading as empty. One detail line per entry,
    # message LAST so its spaces are unambiguous.
    printf 'STASH total=%d unknown=%d\n' "$STASH_ENTRIES" "$STASH_UNKNOWN"
    for _sl in "${STASH_TEXT_LINES[@]+${STASH_TEXT_LINES[@]}}"; do
        printf '%s\n' "$_sl"
    done
fi

exit 0
