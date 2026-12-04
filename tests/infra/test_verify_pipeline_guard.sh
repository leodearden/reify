#!/usr/bin/env bash
# Infrastructure test for task 4626.
# Drift guard for scripts/verify-pipeline-guard.sh — verifies the classifier's
# decision contract (load-bearing vs fast-path-safe paths).
#
# Auto-discovered by tests/infra/run_all.sh AND auto-pulled into task-scope
# when verify.sh changes (matches the task-4523 'scripts/verify.sh ->
# tests/infra/test_verify_*.sh' row in scripts/verify-pipeline-infra-tests.txt).
#
# HERMETICITY. Most of this test drives the classifier script directly, with
# no git operation and no cargo build. The guard's one fork is its planner
# clause (S18 κ #9100): `/usr/bin/python3 -I -B scripts/verify.py
# --print-gates`, a read-only census of the Python planner's declarations,
# consulted lazily — only after every static clause has missed. Pair F drives
# fixture printers through REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES instead.
#
# COST. Know where the time goes before adding to it: every exit-1 verdict of
# requires-full-gate or is-registered, and every --list, pays one planner fork;
# an exit 0 answered by a static clause pays none. Pair F's TIMEOUT case waits
# out its own 2s bound by design. Prefer one captured set matched in-process
# (the Pair E sweep's idiom) over one guard call per path.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || { echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"; exit 1; }
source "$SCRIPT_DIR/test_helpers.sh"

_TMPDIRS=()
cleanup() { for d in "${_TMPDIRS[@]+${_TMPDIRS[@]}}"; do rm -rf "$d"; done; }
trap cleanup EXIT

echo "=== verify-pipeline-guard.sh classifier tests ==="

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

GUARD_SH="$REPO_ROOT/scripts/verify-pipeline-guard.sh"

# run_guard <subcommand> [args...] — invoke the classifier under test.
run_guard() {
    bash "$GUARD_SH" "$@"
}

# assert_exit DESC EXPECTED CMD [args...] — assert CMD exits EXPECTED_CODE.
# Increments the global PASS/FAIL counters from test_helpers.sh.
assert_exit() {
    local desc="$1" expected="$2"
    shift 2
    local actual=0
    "$@" >/dev/null 2>&1 || actual=$?
    if [ "$actual" -eq "$expected" ]; then
        echo "  PASS: $desc"
        PASS=$((PASS + 1))
    else
        echo "  FAIL: $desc (expected exit $expected, got $actual)"
        FAIL=$((FAIL + 1))
    fi
}

# derive_plan_leaves [verify.sh-path] (task 6296) — the LIVE plan-leaf set of
# <verify.sh-path> (default: the real tree's): every directory-qualified,
# repo-relative *.sh path named by a plan-emission statement, one per line,
# sort -u'd. Takes the path as a parameter so (a-bis)'s NEGATIVE CONTROL can
# drive it against a fixture rather than the real tree.
#
# THIS IS AN INDEPENDENT REIMPLEMENTATION of the guard's clause-4 extraction,
# deliberately NOT a call into `--list`. Sourcing the
# leaf list FROM the guard in order to test the guard is circular: if clause
# 4's extraction ever regresses, a guard-sourced list shrinks in LOCKSTEP
# and every "is this leaf load-bearing" assertion below passes VACUOUSLY —
# precisely the silent-vacuity failure this sweep exists to prevent. Two
# independent derivations must AGREE, so any divergence reds.
#
# The duplicated regex is bounded and deliberate. It is modelled on the guard's
# _SH_PATH_ERE / _SH_PATH_NORMALIZE_SED pair (scripts/verify-pipeline-
# guard.sh; the boundary rationale lives with them and is not restated here):
# the same '^[[:space:]]*add(_tool)?[[:space:]]+' STATEMENT anchor, which is
# what excludes '#'-prefixed comment mentions; the same '(^|[^A-Za-z0-9_./-])'
# LEFT and '([^A-Za-z0-9_.-]|$)' RIGHT boundaries, which stop the
# 'other/scripts/x.sh' tail and 'scripts/x.sha256sums' over-matches; and the
# same directory-qualified '+(/…)+' shape, which keeps a bare basename inside a
# diagnostic string out of the set. Those properties are pinned from the GUARD's
# side by Pair E (c); this copy is kept honest from the TEST's side by (a-bis)'s
# set-equality assertion against the hard-coded ground truth, so the duplication
# is self-checking in both directions rather than a second thing to maintain
# blind.
#
# The trailing `|| true` is load-bearing under `set -euo pipefail`: grep exits 1
# on no match, which is a LEGITIMATE EMPTY RESULT here (the guard documents the
# same at its own call sites), and an empty derivation must red LOUDLY at
# (a-bis)'s equality assertion rather than abort the suite mid-file.
derive_plan_leaves() {
    local _vsh="${1:-$REPO_ROOT/scripts/verify.sh}"
    grep -E '^[[:space:]]*add(_tool)?[[:space:]]+' "$_vsh" \
        | grep -oE '(^|[^A-Za-z0-9_./-])(\./)?[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)+\.sh([^A-Za-z0-9_.-]|$)' \
        | sed -E 's|^[^A-Za-z0-9_./-]?(\./)?([A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)+\.sh)[^A-Za-z0-9_.-]?$|\2|' \
        | sort -u \
        || true
}

# ---------------------------------------------------------------------------
# Pair A — core decision contract
# ---------------------------------------------------------------------------

echo ""
echo "-- Pair A: core decision contract --"

# POSITIVE: anchor — scripts/verify.sh is always load-bearing
assert_exit "POSITIVE: scripts/verify.sh is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate scripts/verify.sh

# POSITIVE: static manifest data deps
assert_exit "POSITIVE: .config/nextest.toml is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate .config/nextest.toml

assert_exit "POSITIVE: scripts/occt-touching-crates.txt is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate scripts/occt-touching-crates.txt

# NEGATIVE: fast-path preserved for genuine config-only paths (exit 1).
# These prove the guard stays surgical and does not break the config-only
# fast-path throughput benefit.
assert_exit "NEGATIVE: docs/note.md is fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate docs/note.md

assert_exit "NEGATIVE: dark-factory-orchestrator.yaml is fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate dark-factory-orchestrator.yaml

assert_exit "NEGATIVE: README.md is fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate README.md

# MIXED: the incident shape — any load-bearing file in the diff forces the full gate.
assert_exit "MIXED: docs/note.md + scripts/verify.sh -> full gate required (exit 0)" 0 \
    run_guard requires-full-gate docs/note.md scripts/verify.sh

# STDIN form: pipe paths to 'requires-full-gate' (no args) — supports large diffs
# that would exceed ARG_MAX if passed as positional args.
assert_exit "STDIN: load-bearing file piped in -> full gate required (exit 0)" 0 \
    bash -c 'printf "docs/x.md\nscripts/verify.sh\n" | bash "$1" requires-full-gate' \
    _ "$GUARD_SH"

# NORMALIZATION: a leading './' is stripped defensively — a caller that passes
# './scripts/verify.sh' instead of the canonical 'scripts/verify.sh' should
# still trigger the full gate (guards against a cross-repo caller prefixing './').
assert_exit "NORMALIZE: ./scripts/verify.sh stripped to scripts/verify.sh (exit 0)" 0 \
    run_guard requires-full-gate ./scripts/verify.sh

# --list contract: output must include scripts/verify.sh (one path per line).
assert "--list output includes scripts/verify.sh" \
    bash -c 'bash "$1" --list | grep -qxF "scripts/verify.sh"' \
    _ "$GUARD_SH"

# Usage error: unknown subcommand/flag -> exit 2.
assert_exit "usage: unknown flag --bogus exits 2" 2 \
    run_guard --bogus

# Usage error: no subcommand -> exit 2.
assert_exit "usage: no subcommand exits 2" 2 \
    run_guard

# ---------------------------------------------------------------------------
# Pair B — live sourced-lib auto-derivation (self-healing coverage)
# ---------------------------------------------------------------------------

echo ""
echo "-- Pair B: sourced-lib auto-derivation --"

# REAL-LIB regression: independently derive the live sourced libs from
# verify.sh using the exact anchored grep idiom from make_branch_fixture in
# test_verify_throughput.sh.  For each derived lib L, assert that
# requires-full-gate scripts/L exits 0.  The test never hardcodes the lib set
# — it derives it dynamically, so future additions are automatically covered.
while IFS= read -r _lib; do
    assert_exit "REAL-LIB: scripts/$_lib is load-bearing (sourced by verify.sh)" 0 \
        run_guard requires-full-gate "scripts/$_lib"
done < <(grep -E '^[[:space:]]*source "\$SCRIPT_DIR/' "$REPO_ROOT/scripts/verify.sh" \
         | sed -n 's|.*source "\$SCRIPT_DIR/\([^"]*\)".*|\1|p')

# Incident-sim: a lib-only diff (the #4618/#4624 class) must NOT fast-path.
# These tasks bumped plan-affecting sourced libs and landed green via the
# config-only fast-path, ambushing the next Rust task (#4288) with a RED
# test_verify_throughput.sh (root-caused in esc-4288-206).
assert_exit "INCIDENT-SIM: scripts/occt-scope-lib.sh (lib diff) -> full gate required (exit 0)" 0 \
    run_guard requires-full-gate scripts/occt-scope-lib.sh

# GROUND-TRUTH: hard-coded assertions for the four libs KNOWN to be sourced by
# verify.sh today.  These are independent of the grep|sed derivation loop
# above — if the production extraction regex had a bug (e.g., mishandled an
# indented or multi-word source line), both the loop and the loop's expectation
# would compute the same wrong result, masking the regression.  This
# independent check catches that divergence.
assert "--list includes scripts/occt-scope-lib.sh (hard-coded ground truth)" \
    bash -c 'bash "$1" --list | grep -qxF "scripts/occt-scope-lib.sh"' \
    _ "$GUARD_SH"
assert "--list includes scripts/release-scope-lib.sh (hard-coded ground truth)" \
    bash -c 'bash "$1" --list | grep -qxF "scripts/release-scope-lib.sh"' \
    _ "$GUARD_SH"
assert "--list includes scripts/affected-crates-lib.sh (hard-coded ground truth)" \
    bash -c 'bash "$1" --list | grep -qxF "scripts/affected-crates-lib.sh"' \
    _ "$GUARD_SH"
assert "--list includes scripts/lib_test_semaphore.sh (hard-coded ground truth)" \
    bash -c 'bash "$1" --list | grep -qxF "scripts/lib_test_semaphore.sh"' \
    _ "$GUARD_SH"

assert "--list includes scripts/lib_proc_reaper.sh (auto-derived: direct source in verify.sh)" \
    bash -c 'bash "$1" --list | grep -qxF "scripts/lib_proc_reaper.sh"' \
    _ "$GUARD_SH"

# scripts/lib_slot_acquire.sh is sourced TRANSITIVELY (lib_test_semaphore.sh
# → lib_slot_acquire.sh) — NOT derivable from verify.sh's direct source lines.
# It must be in the static manifest (verify-pipeline-paths.txt) to prevent the
# merge-worker config fast-path from ambushing a Rust task on an edit to it
# alone (the #4618/#4624→#4288 class).  These two assertions pin it as
# load-bearing (RED until scripts/verify-pipeline-paths.txt is updated; GREEN
# after step-6 adds the manifest row).
assert_exit "POSITIVE: scripts/lib_slot_acquire.sh is load-bearing (transitive; exit 0)" 0 \
    run_guard requires-full-gate scripts/lib_slot_acquire.sh

assert "--list includes scripts/lib_slot_acquire.sh (transitive dep; must be in manifest)" \
    bash -c 'bash "$1" --list | grep -qxF "scripts/lib_slot_acquire.sh"' \
    _ "$GUARD_SH"

# scripts/lib_event_log.sh (task 8685) is one level deeper still
# (lib_slot_acquire.sh → lib_event_log.sh), and tests/infra/run_all.sh sources
# it too — the same non-derivable property, so the same manifest-row pin.
assert_exit "POSITIVE: scripts/lib_event_log.sh is load-bearing (transitive; exit 0)" 0 \
    run_guard requires-full-gate scripts/lib_event_log.sh

assert "--list includes scripts/lib_event_log.sh (transitive dep; must be in manifest)" \
    bash -c 'bash "$1" --list | grep -qxF "scripts/lib_event_log.sh"' \
    _ "$GUARD_SH"

# gui/src/__tests__/reifyGrammarCorpus.expected-clean.json is the GUI grammar
# ledger's pin set (S18 PRD D6), read by the vitest ledger and PG-DRIFT-GUI
# today and by the S18 planner from β on. It is data, so neither auto-derivation
# clause can reach it; the row keeps a JSON-only diff off the merge worker's
# config fast path. The guard checks set membership of the path string only.
assert_exit "POSITIVE: gui/src/__tests__/reifyGrammarCorpus.expected-clean.json is load-bearing (GUI grammar-pin data; manifest row; exit 0)" 0 \
    run_guard requires-full-gate gui/src/__tests__/reifyGrammarCorpus.expected-clean.json

assert "--list includes gui/src/__tests__/reifyGrammarCorpus.expected-clean.json (static manifest row)" \
    bash -c 'bash "$1" --list | grep -qxF "gui/src/__tests__/reifyGrammarCorpus.expected-clean.json"' \
    _ "$GUARD_SH"

# SYNTHETIC self-healing: build a throwaway verify.sh copy with a fake source
# line appended, prove the classifier auto-covers the new lib via
# REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH — no manifest edit needed.
_SYNTH_DIR="$(mktemp -d)"
_TMPDIRS+=("$_SYNTH_DIR")
_SYNTH_VERIFY="$_SYNTH_DIR/verify.sh"
cp "$REPO_ROOT/scripts/verify.sh" "$_SYNTH_VERIFY"
printf '\nsource "$SCRIPT_DIR/zzz-synthetic-lib.sh"\n' >> "$_SYNTH_VERIFY"

assert_exit "SYNTHETIC: zzz-synthetic-lib.sh auto-covered after injection (exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-synthetic-lib.sh' \
    _ "$_SYNTH_VERIFY" "$GUARD_SH"

# DERIVATION PRECISION: a sibling that is NOT source'd must remain fast-path-safe.
# Proves the classifier flags ONLY actually-sourced libs, not every script
# under scripts/.
assert_exit "PRECISION: scripts/zzz-not-sourced.sh NOT sourced -> fast-path-safe (exit 1)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-not-sourced.sh' \
    _ "$_SYNTH_VERIFY" "$GUARD_SH"

# ---------------------------------------------------------------------------
# Pair C — doc-sync clause (task 4955)
# ---------------------------------------------------------------------------
#
# Recurrence prevention for the 2026-07-02 W8 incident (esc-4791-35 /
# esc-4906-34): the CLAUDE.md radical trim moved the verify-pipeline
# operational digest into docs/notes/verify-pipeline-knobs.md and landed via
# the merge-worker trivial-pass fast-path (scope=config, non-Rust/non-TS
# diff). That fast-path skipped tests/infra/run_all.sh, so
# test_verify_compile_gate.sh W8 (which greps that doc for compile-gate knob
# strings) never ran at merge, and main went RED on the next task. This is
# the doc-side analogue of the #4618/#4624->#4288 script-side ambush that
# Pair B already guards for verify-pipeline libs.

echo ""
echo "-- Pair C: doc-sync clause --"

DOC_SYNC_MANIFEST="$REPO_ROOT/scripts/doc-sync-paths.txt"

# (a) POSITIVE + ground-truth: hard-coded assertions for the incident doc and
# one other, independent of the self-healing loop in (b) below -- if the
# manifest-reading loop had a bug, both the loop and its expectation would
# compute the same wrong result, masking a regression. This mirrors Pair B's
# REAL-LIB-loop-plus-GROUND-TRUTH split.
assert_exit "POSITIVE: docs/notes/verify-pipeline-knobs.md is load-bearing (W8 incident doc; exit 0)" 0 \
    run_guard requires-full-gate docs/notes/verify-pipeline-knobs.md

assert "--list includes docs/notes/verify-pipeline-knobs.md (hard-coded ground truth)" \
    bash -c 'bash "$1" --list | grep -qxF "docs/notes/verify-pipeline-knobs.md"' \
    _ "$GUARD_SH"

assert_exit "POSITIVE: docs/notes/verify-scope-throughput.md is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate docs/notes/verify-scope-throughput.md

assert "--list includes docs/notes/verify-scope-throughput.md (hard-coded ground truth)" \
    bash -c 'bash "$1" --list | grep -qxF "docs/notes/verify-scope-throughput.md"' \
    _ "$GUARD_SH"

# (b) SELF-HEALING loop: dynamically derive the doc-sync set from
# scripts/doc-sync-paths.txt (guarded so this block is vacuous, not an error,
# before the manifest exists in step-2) and assert EACH entry routes to the
# full gate. This auto-covers every future manifest addition without a test
# edit (mirrors Pair B's sourced-lib loop).
if [ -f "$DOC_SYNC_MANIFEST" ]; then
    while IFS= read -r _doc; do
        assert_exit "SELF-HEALING: $_doc is load-bearing (doc-sync-paths.txt entry; exit 0)" 0 \
            run_guard requires-full-gate "$_doc"
    done < <(grep -v '^\s*#' "$DOC_SYNC_MANIFEST" | grep -v '^\s*$')
fi

# (c) PRECISION negative: a docs/ path NOT registered in doc-sync-paths.txt
# stays fast-path-safe. Proves the clause is surgical (does not blanket-route
# all of docs/), preserving the config-only fast-path throughput benefit.
# (The existing Pair A docs/note.md / README.md negatives already cover the
# generic case.)
assert_exit "PRECISION: docs/notes/unregistered-example.md NOT in doc-sync-paths.txt -> fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate docs/notes/unregistered-example.md

# (d) ANTI-DRIFT sweep: independently re-derive every doc a tests/infra check
# cites by grepping tests/infra/*.sh for the $REPO_ROOT/docs/...\.md literal
# form each such check uses to locate its target, and assert EACH one is
# REGISTERED. This is the recurrence guard: a FUTURE doc-sync grep added on a
# new doc that is registered in NEITHER registry goes RED here until it is.
#
# THE PREDICATE IS "REGISTERED", NOT "REQUIRES FULL GATE" (task 6857, filed
# from esc-6758-2). It used to be the latter, which sees only ONE of reify's
# two registration cost points and so called a surgical-only registration
# drift; the only remedy that left a task was to stop matching the grep above,
# which silently shrinks this population and teaches the next author the same
# dodge. Asking `is-registered` removes the false positive without touching the
# population heuristic, whose whole value is that it enrols docs by TEXTUAL
# COINCIDENCE — i.e. without the author's cooperation.
#
# CANONICAL WRITE-UP — the two cost points, the full matched-set list, and the
# caution that exit 0 there means REGISTERED and not FULL GATE REQUIRED: the
# `is-registered` entry in scripts/verify-pipeline-guard.sh's header. It owns
# that rationale; this file deliberately carries no second copy of it.
#
# THE RECURRENCE GUARD IS UNCHANGED IN STRENGTH: membership in either registry
# is always a deliberate registration, so a genuinely unregistered new doc still
# goes RED here. And no full-gate coverage is lost by the switch — sub-block (b)
# SELF-HEALING already asserts requires-full-gate exit 0 for EVERY
# doc-sync-paths.txt entry, independently of this population.
#
# The regex is anchored to the literal "$REPO_ROOT/docs/" prefix, which
# deliberately (i) excludes the bare-path negative fixtures used above and in
# Pair A (docs/note.md, docs/notes/unregistered-example.md are passed WITHOUT
# the $REPO_ROOT/ prefix), and (ii) does not self-match this grep's own
# pattern text below -- the character class [A-Za-z0-9._/-] excludes '[', so
# the match breaks immediately after ".../docs/" at the literal '[' character.
#
# NON-VACUITY FIRST. The population is derived, so a silently-broken derivation
# regex would make this entire clause a no-op that reds NOTHING: the loop body
# would never execute, the suite's assertion count would quietly drop, and the
# recurrence guard would be dead while looking perfectly healthy. Capture the
# population and assert it is non-empty BEFORE looping over it — the same
# anti-vacuity net Pair E's PRECONDITIONs give its sweep.
_ANTI_DRIFT_DOCS="$(grep -hoE '\$REPO_ROOT/docs/[A-Za-z0-9._/-]*\.md' "$SCRIPT_DIR"/*.sh \
                    | sed 's#^\$REPO_ROOT/##' | sort -u)"

assert "NON-VACUITY: the ANTI-DRIFT sweep derived a NON-EMPTY doc population (a broken regex would silently make every assertion below vanish)" \
    bash -c '[ -n "$1" ]' _ "$_ANTI_DRIFT_DOCS"

while IFS= read -r _doc; do
    [ -n "$_doc" ] || continue
    assert_exit "ANTI-DRIFT: $_doc (grepped from tests/infra/*.sh) is registered — add it to scripts/doc-sync-paths.txt for the full gate, or scripts/verify-pipeline-infra-tests.txt for the citing-test subset (exit 0)" 0 \
        run_guard is-registered "$_doc"
done <<< "$_ANTI_DRIFT_DOCS"

# (e) The `is-registered` membership predicate (task 6857, filed from esc-6758-2)
#
# CONTRACT PINS for the subcommand clause (d) above now asks. The rationale for
# the switch lives in exactly ONE place -- the `is-registered` entry in
# scripts/verify-pipeline-guard.sh's header, which owns the matched sets, the
# two registration cost points, and the caution that exit 0 there means
# REGISTERED and not FULL GATE REQUIRED. What follows PINS that contract rather
# than restating it: each assertion's comment says only what THAT case buys.
# The NO-LEAK pins at the end are what keep the two subcommands' shared exit-0
# spelling from converging into one answer.

# POSITIVE (doc-sync registry): the blunt cost point still answers 0.
assert_exit "IS-REGISTERED: docs/notes/verify-pipeline-knobs.md is registered (doc-sync-paths.txt; exit 0)" 0 \
    run_guard is-registered docs/notes/verify-pipeline-knobs.md

# POSITIVE (surgical registry ONLY) -- THE observed instance from esc-6758-2.
# It is a key in scripts/verify-pipeline-infra-tests.txt (row ->
# tests/infra/test_spec_anchor_lint.sh) and is deliberately NOT in
# doc-sync-paths.txt: a prose note whose only coupling is one link-rot grep
# must not route every edit of itself to a global gate.
assert_exit "IS-REGISTERED: docs/notes/spec-anchor-contract.md is registered SURGICALLY ONLY (verify-pipeline-infra-tests.txt row; exit 0)" 0 \
    run_guard is-registered docs/notes/spec-anchor-contract.md

# POSITIVE (path-kind agnostic): the predicate is not docs/-only. This map key
# is a .py script that requires-full-gate reports 1 for (measured), so it is a
# genuine RED against a docs-only or full-gate-only reading of the predicate.
assert_exit "IS-REGISTERED: scripts/prd-capability-check.py is registered (map key, non-doc; exit 0)" 0 \
    run_guard is-registered scripts/prd-capability-check.py

# NEGATIVE -- the recurrence guard's teeth. A path in NEITHER registry (nor any
# other static clause) is unregistered, so a genuinely new unregistered doc-sync
# grep still reds clause (d). Same fixture path Pair C (c) PRECISION uses.
assert_exit "IS-REGISTERED: docs/notes/unregistered-example.md in NEITHER registry -> not registered (exit 1)" 1 \
    run_guard is-registered docs/notes/unregistered-example.md

# NEGATIVE -- the widened set is still BOUNDED: unioning _SORTED_SET and the
# map keys did not blanket-register docs/.
assert_exit "IS-REGISTERED: docs/note.md is not registered (widened set is still bounded; exit 1)" 1 \
    run_guard is-registered docs/note.md

# ARITY -- a membership query takes EXACTLY one path. requires-full-gate uses
# ANY-semantics over many paths because "does this DIFF need the gate" is
# genuinely a disjunction; "is this path registered" reads as a conjunction, so
# a multi-arg form would silently pick one of two plausible meanings. Refusing
# it makes the surface state the question instead of guessing.
assert_exit "ARITY: is-registered with ZERO args is a usage error (exit 2; no stdin mode)" 2 \
    bash -c 'bash "$1" is-registered < /dev/null' _ "$GUARD_SH"

assert_exit "ARITY: is-registered with TWO paths is a usage error (ANY/ALL ambiguity refused, not guessed; exit 2)" 2 \
    run_guard is-registered docs/notes/verify-pipeline-knobs.md docs/note.md

# STDOUT PIN -- the merge worker parses the guard's stdout as `result=$(...)`.
# is-registered must write NOTHING there on EITHER route, so a future caller
# cannot come to depend on output this subcommand does not promise. stderr is
# left UNREDIRECTED on purpose: a diagnostic written to stderr is permitted,
# one written to stdout is not, and only leaving stderr alone tells them apart.
assert "STDOUT CONTRACT: is-registered prints NOTHING on stdout on the MATCH route (exit 0)" \
    bash -c '_o=$(bash "$1" is-registered docs/notes/spec-anchor-contract.md); [ -z "$_o" ]' \
    _ "$GUARD_SH"

assert "STDOUT CONTRACT: is-registered prints NOTHING on stdout on the NO-MATCH route (exit 1)" \
    bash -c '_o=$(bash "$1" is-registered docs/note.md) || true; [ -z "$_o" ]' \
    _ "$GUARD_SH"

# NO-LEAK PINS — the mechanical encoding of task 6857's RULED-SEPARATELY
# decision: the surgical registry is read LAZILY inside the is-registered
# branch and is never folded into _SET. Folding it in would route every edit of
# every surgically registered artifact to the full global gate -- spending
# exactly the throughput Pair C (c) PRECISION exists to protect, and silently
# rewriting the cross-repo merge-worker contract that consumes exit 0.
assert_exit "NO-LEAK: docs/notes/spec-anchor-contract.md stays fast-path-safe for requires-full-gate (surgical != full gate; exit 1)" 1 \
    run_guard requires-full-gate docs/notes/spec-anchor-contract.md

assert "NO-LEAK: --list does NOT contain docs/notes/spec-anchor-contract.md (map keys never enter _SET)" \
    bash -c '! bash "$1" --list | grep -qxF "docs/notes/spec-anchor-contract.md"' \
    _ "$GUARD_SH"

# (e-bis) SYNTHETIC / PRECISION for the SURGICAL registry (task 6857).
#
# A direct transposition of the SYNTHETIC / DERIVATION PRECISION pair the
# doc-sync manifest already has (just below), onto the second registry. Both
# halves matter: SYNTHETIC proves the clause is SELF-HEALING — a future
# verify-pipeline-infra-tests.txt row is auto-covered with no edit to this test
# — and PRECISION proves it flags only the rows the map actually carries.
#
# The two ROW-SHAPE cases are the ones that could not be written against the
# real map at all, because it carries no malformed row today: they pin that the
# query point's notion of an ACTIVE ROW matches verify.sh's select_infra_tests(),
# which is the consumer that decides what a row actually buys.
_SYNTH_INFRA_MAP_DIR="$(mktemp -d)"
_TMPDIRS+=("$_SYNTH_INFRA_MAP_DIR")
_SYNTH_INFRA_MAP="$_SYNTH_INFRA_MAP_DIR/verify-pipeline-infra-tests.txt"
cat > "$_SYNTH_INFRA_MAP" <<'SYNTH_MAP_EOF'
# synthetic map (task 6857) — comment rows must be skipped like the real one
docs/zzz-synthetic-surgical.md    tests/infra/test_zzz_synthetic.sh
docs/zzz-no-glob.md
docs/zzz-key.md    scripts/zzz-not-a-key.sh
SYNTH_MAP_EOF

# SYNTHETIC — the SELF-HEALING half: a key present only in the INJECTED map
# answers 0, so a future row in the real map is auto-covered with no edit to
# this test. It doubles as the pin that the knob is honoured AT ALL — without
# it, every case below could be reading the real map and passing for the wrong
# reason.
assert_exit "SYNTHETIC: docs/zzz-synthetic-surgical.md auto-covered after map injection (self-healing; exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP="$1" bash "$2" is-registered docs/zzz-synthetic-surgical.md' \
    _ "$_SYNTH_INFRA_MAP" "$GUARD_SH"

# The cases below are regression pins on the ROW PARSE — what the guard counts
# as an ACTIVE ROW, and which field of one is a KEY. Each is driven through the
# same injected map, so each states a property of the PARSE rather than of the
# real registry's current contents.

# PRECISION: a sibling not listed in the injected map stays unregistered —
# the clause does not blanket-register every docs/zzz-*.md.
assert_exit "PRECISION: docs/zzz-not-in-map.md absent from the injected map -> not registered (exit 1)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP="$1" bash "$2" is-registered docs/zzz-not-in-map.md' \
    _ "$_SYNTH_INFRA_MAP" "$GUARD_SH"

# MALFORMED-ROW: a ONE-FIELD row is NOT an active registration. verify.sh's
# select_infra_tests() requires BOTH fields non-empty before it selects
# anything, so such a row selects no test and buys nothing; calling it
# "registered" would let the anti-drift sweep pass on a path that is in truth
# unguarded. The query point must not disagree with the consumer.
assert_exit "MALFORMED-ROW: docs/zzz-no-glob.md has no glob field -> selects no test -> not registered (exit 1)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP="$1" bash "$2" is-registered docs/zzz-no-glob.md' \
    _ "$_SYNTH_INFRA_MAP" "$GUARD_SH"

# GLOB-FIELD PRECISION: only the FIRST field is a KEY. The second field is a
# test-selection glob, not a registered artifact, and must never be harvested as
# one -- otherwise every guarding test in the map would silently register
# itself and the map's second column would become an unreviewed registry.
# Spelled with a non-infra glob (scripts/zzz-not-a-key.sh) precisely so the
# tests/infra/*.sh clause cannot mask the answer.
assert_exit "GLOB-FIELD PRECISION: scripts/zzz-not-a-key.sh is only a row's SECOND field -> not a key -> not registered (exit 1)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP="$1" bash "$2" is-registered scripts/zzz-not-a-key.sh' \
    _ "$_SYNTH_INFRA_MAP" "$GUARD_SH"

# ...and the companion that makes the case above legible: an infra-test path IS
# registered, but via the OPEN-ENDED GLOB CLAUSE, never because some row happens
# to name it. TAKEN ALONE this assertion cannot tell those two mechanisms apart
# -- the injected map's first row names exactly this path, so a (hypothetical)
# second-field harvest would answer 0 here too. The MISSING-MAP pair below
# supplies the discriminator, by taking the map away entirely.
assert_exit "GLOB-CLAUSE: tests/infra/test_zzz_synthetic.sh is registered via the tests/infra/*.sh glob, not via the row that names it (exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP="$1" bash "$2" is-registered tests/infra/test_zzz_synthetic.sh' \
    _ "$_SYNTH_INFRA_MAP" "$GUARD_SH"

# MISSING MAP — the graceful degradation registry_keys() promises
# (`[ -f "$_infra_tests_map" ] || return 0`: an absent map yields NO KEYS rather
# than an error). It is the one failure mode that arm explicitly handles, and it
# would regress SILENTLY: drop the -f test and a missing map becomes a `set -e`
# abort or a bare grep error, both of which surface as a non-zero exit that
# every caller reads as an ordinary NOT-REGISTERED verdict. The exit code alone
# is therefore NOT a sufficient pin, so the first assertion additionally
# requires the arm to REACH its own documented no-match diagnostic, and to do so
# without grep ever having been handed the missing file.
_MISSING_INFRA_MAP="$_SYNTH_INFRA_MAP_DIR/does-not-exist.txt"

assert "MISSING MAP: is-registered REACHES its documented no-match route (exit 1 + the guard's own diagnostic, no grep error) instead of aborting en route" \
    bash -c '
        _err=$(REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP="$1" \
               bash "$2" is-registered docs/notes/spec-anchor-contract.md 2>&1 >/dev/null) \
            && _rc=0 || _rc=$?
        [ "$_rc" -eq 1 ]                                  || exit 1
        case "$_err" in *"NOT registered"*) ;; *) exit 1 ;; esac
        case "$_err" in *"No such file"*) exit 1 ;; esac
    ' _ "$_MISSING_INFRA_MAP" "$GUARD_SH"

# ...and the discriminator the GLOB-CLAUSE case above needs: with NO map at all
# the same infra-test path STILL answers 0, which can only be the glob clause
# talking. Together the two MISSING-MAP assertions cover both verdict routes
# through an absent map, so the degradation cannot regress on one of them only.
assert_exit "MISSING MAP: the glob clause alone still answers 0 with no map whatsoever (the verdict is not row-derived; exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_INFRA_TESTS_MAP="$1" bash "$2" is-registered tests/infra/test_zzz_synthetic.sh' \
    _ "$_MISSING_INFRA_MAP" "$GUARD_SH"

# SYNTHETIC self-healing: build a throwaway doc-sync manifest containing only
# a synthetic path, prove the classifier auto-covers it via
# REIFY_VERIFY_PIPELINE_GUARD_DOC_SYNC_PATHS — no real-manifest edit needed.
# Mirrors Pair B's SYNTHETIC/PRECISION pair for the sourced-lib override.
_SYNTH_DOC_SYNC_DIR="$(mktemp -d)"
_TMPDIRS+=("$_SYNTH_DOC_SYNC_DIR")
_SYNTH_DOC_SYNC_MANIFEST="$_SYNTH_DOC_SYNC_DIR/doc-sync-paths.txt"
printf 'docs/zzz-synthetic-doc-sync.md\n' > "$_SYNTH_DOC_SYNC_MANIFEST"

assert_exit "SYNTHETIC: docs/zzz-synthetic-doc-sync.md auto-covered after injection (exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_DOC_SYNC_PATHS="$1" bash "$2" requires-full-gate docs/zzz-synthetic-doc-sync.md' \
    _ "$_SYNTH_DOC_SYNC_MANIFEST" "$GUARD_SH"

# DERIVATION PRECISION: a sibling NOT listed in the temp manifest must remain
# fast-path-safe. Proves the clause flags ONLY the docs the override manifest
# actually lists, not every docs/zzz-*.md path.
assert_exit "PRECISION: docs/zzz-not-registered.md NOT in synthetic manifest -> fast-path-safe (exit 1)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_DOC_SYNC_PATHS="$1" bash "$2" requires-full-gate docs/zzz-not-registered.md' \
    _ "$_SYNTH_DOC_SYNC_MANIFEST" "$GUARD_SH"

# ---------------------------------------------------------------------------
# Pair D — infra-test glob clause (task 5256)
# ---------------------------------------------------------------------------
#
# Recurrence prevention for the 2026-07-19 incident (tasks 5247/5249, PRD
# docs/prds/merge-gate-health.md W3a): unregistered NEW tests/infra/*.sh files
# landed via the dark-factory merge-worker trivial-pass fast-path (only the
# two explicitly-listed infra entries in verify-pipeline-paths.txt --
# tests/infra/run_all.sh and tests/infra/run-all-ambient-vars.manifest -- were
# load-bearing), skipping the full gate and deterministically redding main. A
# literal-per-file manifest line cannot cover not-yet-existent infra tests, so
# ANY tests/infra/*.sh path must be treated as load-bearing via an open-ended
# glob clause in the guard itself. Neither manifest entry is used as a
# positive below -- every positive here is a genuine RED against the
# pre-task-5256 guard.
#
# WIDENED TO `.py` (task 7626). Arm 2 of the bash-to-Python migration policy
# (docs/notes/infra-test-bash-to-python-migration-policy.md) moves an EXISTING
# gate member's body into a `.py` sibling behind a thin `test_<name>.sh`
# wrapper. The wrapper stays a gate member via the original `.sh` glob, but the
# hundreds of lines that actually assert anything move into the `.py` -- which
# the pre-7626 clause could not see, so editing them classified as config-only
# and rode the merge-worker trivial-pass. Measured before the fix: the wrapper
# tests/infra/test_verify_env_ambient_isolation.sh -> exit 0, its sibling
# tests/infra/test_verify_env_ambient_isolation.py -> exit 1 -- i.e. the
# identical assertion edit changed route purely by moving file. Cases (k)-(o)
# pin the widening to `\.(sh|py)$` across BOTH dispatch arms; (p)-(r) pin what
# it must still refuse.

echo ""
echo "-- Pair D: infra-test glob clause --"

# (a) POSITIVE: an existing infra test file (this file itself).
assert_exit "POSITIVE: tests/infra/test_verify_pipeline_guard.sh is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate tests/infra/test_verify_pipeline_guard.sh

# (b) INCIDENT SIGNAL: the 5247/5249 incident shape -- a brand-new infra test
# path that need not exist on disk (this is a pure path classifier).
assert_exit "INCIDENT SIGNAL: tests/infra/test_anything.sh is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate tests/infra/test_anything.sh

# (c) PRD SIGNAL: the exact example path from merge-gate-health.md W3a.
assert_exit "PRD SIGNAL: tests/infra/test_x.sh is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate tests/infra/test_x.sh

# (d) BREADTH: a non-test_-prefixed .sh proves the rule is *.sh, not
# test_*.sh (e.g. test_helpers.sh, sourced by every test, must be covered
# too).
assert_exit "BREADTH: tests/infra/zzz_helper.sh (non-test_-prefixed) is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate tests/infra/zzz_helper.sh

# (e) MIXED: the incident shape -- a config-only file alongside a new infra
# test in the same diff must still force the full gate.
assert_exit "MIXED: docs/note.md + tests/infra/test_new.sh -> full gate required (exit 0)" 0 \
    run_guard requires-full-gate docs/note.md tests/infra/test_new.sh

# (f) STDIN form: pipe paths to 'requires-full-gate' (no args) -- supports
# large diffs that would exceed ARG_MAX if passed as positional args.
assert_exit "STDIN: infra test piped in -> full gate required (exit 0)" 0 \
    bash -c 'printf "docs/x.md\ntests/infra/test_new.sh\n" | bash "$1" requires-full-gate' \
    _ "$GUARD_SH"

# (g) NORMALIZE: a leading './' is stripped defensively before the glob
# match runs, so a caller-prefixed './tests/infra/test_new.sh' still routes
# to the full gate.
assert_exit "NORMALIZE: ./tests/infra/test_new.sh stripped then glob-matched (exit 0)" 0 \
    run_guard requires-full-gate ./tests/infra/test_new.sh

# (h) PRECISION: a non-.sh file under tests/infra stays fast-path-safe -- the
# glob is surgical to .sh, not a blanket route for all of tests/infra/.
assert_exit "PRECISION: tests/infra/zzz-not-a-script.txt NOT .sh -> fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate tests/infra/zzz-not-a-script.txt

# (i) PRECISION: a .sh file OUTSIDE tests/infra is not caught by this clause
# (proves the tests/infra/ prefix requirement).
assert_exit "PRECISION: scripts/zzz-not-infra.sh OUTSIDE tests/infra -> fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate scripts/zzz-not-infra.sh

# (j) PRECISION: an unanchored substring path is not caught (proves ^
# anchoring to the repo-relative form, not a 'contains tests/infra/'
# substring match).
assert_exit "PRECISION: other/tests/infra/test_z.sh unanchored -> fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate other/tests/infra/test_z.sh

# (k) POSITIVE, `.py` arm: the first Arm 2 product, ported by task 7626. Its
# `.sh` wrapper is ~28 lines of delegation; the ~540 lines that run the real
# nested test_occt_flock_gate.sh under the production ambient live here. This
# is the regression that motivated the widening, so it leads the `.py` cases.
assert_exit "POSITIVE: tests/infra/test_verify_env_ambient_isolation.py (Arm 2 sibling) is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate tests/infra/test_verify_env_ambient_isolation.py

# (l) POSITIVE, `.py` arm: the pre-existing Arm 1 product, on the tree since
# before task 7626 -- so this gap was already live, not introduced by the port.
assert_exit "POSITIVE: tests/infra/test_flake_density_report.py (Arm 1 sibling) is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate tests/infra/test_flake_density_report.py

# (m) BREADTH, the `.py` analogue of (d), and the case that settles the rule's
# shape as `\.(sh|py)$` rather than `test_.*\.py`. cpu_gov_instrument.py is not
# a test at all: it is a Python helper that test_cpu_load_governance.sh drives
# directly (INSTRUMENT= at :239; SELF-1..SELF-6a at :438-486 assert its exits
# and its CLI), and that file's own :24 records it as deliberately NOT
# test_*.sh. Exactly as test_helpers.sh forces (d), this live load-bearing
# helper forbids a test_-prefixed-only widening.
assert_exit "BREADTH: tests/infra/cpu_gov_instrument.py (non-test_-prefixed helper) is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate tests/infra/cpu_gov_instrument.py

# (n) INCIDENT SIGNAL, the (b)-analogue for Python: a path that need not exist
# on disk (this is a pure path classifier), so the clause covers ports not yet
# written rather than only the three `.py` files that exist today.
assert_exit "INCIDENT SIGNAL: tests/infra/test_anything.py is load-bearing (exit 0)" 0 \
    run_guard requires-full-gate tests/infra/test_anything.py

# (o) IS-REGISTERED ARM. The glob is consulted by TWO dispatch arms --
# requires-full-gate and is-registered -- and a widening applied to only one
# leaves the membership predicate lying to its caller (and to the ANTI-DRIFT
# sweep above, which routes entirely through is-registered). Sited here rather
# than beside the synthetic-map GLOB-CLAUSE case in Pair C, because that case
# needs an injected map to discriminate a glob hit from a row hit, whereas this
# one is about the `.py` widening and belongs with the cases that motivate it.
# DISCRIMINATING only if the queried path carries NO
# verify-pipeline-infra-tests.txt map row: is-registered tries (i) the static
# set, (ii) this shared glob, (iii) an exact match against the map's
# registry_keys, in that order (verify-pipeline-guard.sh :845, :853, :859) --
# a path WITH a row answers exit 0 from clause (iii) regardless of what the
# glob matches, so a one-arm revert of the `.py` widening would go
# undetected. Not hypothetical: this case queried
# tests/infra/test_flake_density_report.py until task 7044 registered that
# exact path as a map row (Arm 1's own selection-gap fix) and silently
# hollowed this case out. Re-pointed at the synthetic
# tests/infra/test_anything.py -- the same literal (n) already uses on the
# requires-full-gate arm -- so the no-row precondition is structural (a path
# naming no artifact can never acquire a row) rather than a contingent fact
# about today's map that a future registration task could quietly re-break.
# MEASURED: narrow _INFRA_GLOB_ERE at :296 to `^tests/infra/[^/]*\.sh$` and
# re-run -- this case reds (exit 1) because clause (iii) has nothing to fall
# back on for this path.
assert_exit "GLOB-CLAUSE: is-registered agrees about tests/infra/test_anything.py (exit 0) -- BOTH arms widened, and no map row can mask a one-arm revert" 0 \
    run_guard is-registered tests/infra/test_anything.py

# (p) PRECISION, the single-directory anchor survives the alternation edit. The
# `[^/]*` component must keep applying to `.py` exactly as it does to `.sh`.
# WAS VACUOUS when written, against the pre-7626 `.sh`-only clause, and has
# been DISCRIMINATING since the widening landed two commits later in this same
# change. MEASURED, not inferred: relax `[^/]*` to `.*` and re-run -- this case
# is the only one of the 177 that reds.
assert_exit "PRECISION: tests/infra/sub/nested.py is not single-directory -> fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate tests/infra/sub/nested.py

# (q) PRECISION, the extension set stays CLOSED at exactly {sh, py}; a blanket
# "any file under tests/infra" would drag every fixture and .manifest into the
# full gate. HONEST NOTE: (h) above already pins this property from the `.sh`
# era and a `[a-z]+` drift would red both, so this is a deliberate restatement
# rather than an independent discriminator -- sited with the `.py` cases so
# that whoever comes to add a THIRD extension meets the closure pin where they
# are already working. Was vacuous when written for the same reason as (p),
# and is live now for the same reason. MEASURED: widening the constant to
# `[^/]*\.[a-z]+$` reds this case and (h) together, exactly as the note
# predicts.
assert_exit "PRECISION: tests/infra/zzz_fixture.txt is neither .sh nor .py -> fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate tests/infra/zzz_fixture.txt

# (r) NON-REGRESSION, the neighbour that constrains the fix's shape: the
# widening must be DIRECTORY-ANCHORED, not "any .py anywhere".
# scripts/prd-capability-check.py is registered SURGICALLY via a map row, and
# Pair C's assertion of that is a genuine RED against a full-gate-only reading
# of `is-registered` ONLY because requires-full-gate reports 1 for it. That was
# recorded there as a measured aside; making it an assertion here means a
# `.py`-anywhere widening reds HERE, instead of silently hollowing out Pair C's
# case into a tautology. Was vacuous when written for the same reason as (p),
# and is live now for the same reason. MEASURED: dropping the `^tests/infra/`
# anchor reds this case along with eleven others.
assert_exit "NON-REGRESSION: scripts/prd-capability-check.py is a .py OUTSIDE tests/infra -> fast-path-safe (exit 1)" 1 \
    run_guard requires-full-gate scripts/prd-capability-check.py

# ---------------------------------------------------------------------------
# Pair E — emitted-gate plan-line derivation (task 6320)
# ---------------------------------------------------------------------------
#
# ORIGIN: task 6243's reviewer_comprehensive completeness comment — 6243
# registered two emitted gate scripts by hand
# (check-nan-safe-ordering.sh, check-compute-trampoline-registration.sh) and
# the reviewer observed that its siblings share the identical defect.
#
# DEFECT: verify.sh's lint plan invokes these gate scripts via EMITTED plan
# lines -- add() / add_tool() (grep `^add() {` and `^add_tool() {` in
# scripts/verify.sh; the only two PLAN+= sites) -- and never `source`s them. The guard's live sourced-lib
# clause therefore cannot see them, so a gate-script-only diff is classified
# config-only and takes the dark-factory merge-worker trivial-pass fast-path,
# skipping the full gate. That is exactly the #4618/#4624 -> #4288 ambush
# class Pair B already guards for sourced libs: the gate script lands green
# without ever having been run, and the NEXT task eats the RED.
#
# Fix shape: a LIVE derivation clause (like Pair B's, not like a manifest
# row), so a future emitted gate is covered with no manifest edit at all.

echo ""
echo "-- Pair E: emitted-gate plan-line derivation --"

# (a) GROUND-TRUTH: a hard-coded, literal list of every gate script emitted by
# verify.sh's plan today. Deliberately NOT derived from verify.sh: a
# derivation-driven loop alone would go silently VACUOUS (not red) if a future
# plan-emission refactor broke the extraction, so this hard-coded tier is the
# anti-drift net. Mirrors Pair B's REAL-LIB-loop + GROUND-TRUTH split and Pair
# C's (a)/(b) split for the same reason.
#
# THAT RATIONALE STILL HOLDS — and is why this tier was not replaced by a
# derivation when task 6296 arrived. What CHANGED is what keeps it honest.
# Hand-maintained is exactly how it rotted: it sat at ten entries while
# verify.sh's plan grew to thirteen. It is now pinned by (a-bis)'s SET-EQUALITY
# assertion against the live derivation, so this list stays the anti-vacuity net
# it was written to be while no longer being the thing that silently goes stale.
#
# HISTORICAL (task 6320's TDD note, kept for provenance): this list was RED
# until 6320's own step-2 added the emitted-gate derivation clause, for the
# seven entries from check-manifold-deps.sh through test_pm_standardization.sh
# (measured exit 1 at HEAD fee75336ca). check-nan-safe-ordering.sh and
# check-compute-trampoline-registration.sh were already GREEN via their
# task-6243 rows in scripts/verify-pipeline-paths.txt. Named rather than
# described by POSITION, because task 6296 appended three more entries below and
# a positional reference ("the last two") silently retargeted.
#
# AMENDMENT (reviewer_comprehensive completeness): tests/sync_comments_test.sh
# is the TENTH emitted gate and shares the identical ambush class -- verify.sh
# :2627 emits `add_tool "if test -f tests/sync_comments_test.sh; then ... bash
# tests/sync_comments_test.sh; ..."`. It was missed purely because the first
# cut of the derivation hard-coded a `scripts/` prefix; measured exit 1 (fast-
# path safe) with no row in verify-pipeline-paths.txt or doc-sync-paths.txt.
# Listing it HERE, in the prefix-agnostic ground truth, is what keeps the
# clause honest about covering the whole emitted-gate class rather than one
# directory of it.
_PAIR_E_PLAN_LEAF_GROUND_TRUTH=(
    scripts/check-manifold-deps.sh
    scripts/check-infra-classification-manifest.sh
    scripts/check-harness-baseline-registration.sh
    scripts/tree-sitter-generate.sh
    scripts/ensure-gui-sidecar-placeholder.sh
    scripts/check_event_inventory.sh
    scripts/test_pm_standardization.sh
    scripts/check-nan-safe-ordering.sh
    scripts/check-compute-trampoline-registration.sh
    tests/sync_comments_test.sh
    # The three below were added by task 6296, each for a DIFFERENT reason. The
    # notes are not decoration: two of them look odd enough that a future reader
    # would otherwise be tempted to "clean them up" out of the list, which would
    # red (a-bis) and invite editing the assertion instead of the array.
    #
    # THE DRIFT ITSELF. Emitted twice by verify.sh's plan — once as `ensure`,
    # once as `check`. Landed with task #5629 and was never added here, which is
    # the gap task 6296 was filed for; this file did not mention it at all.
    # Covered by the guard's emitted-gate clause, so it needs NO
    # verify-pipeline-paths.txt row.
    scripts/tree-sitter-freshness.sh
    # verify.sh invokes ITSELF as a plan leaf (the psi-gate and compile-gate
    # sub-invocations). Its exit-0 verdict is OVER-DETERMINED — it is also the
    # guard's clause-1 anchor, asserted directly in Pair A — so it proves
    # nothing new about the guard. It is listed because it IS a plan leaf and
    # set equality against the live derivation demands it; dropping it to tidy
    # the "redundant" entry breaks (a-bis).
    scripts/verify.sh
    # Emitted by the infra-test plan line. Also over-determined: separately
    # covered BOTH by the guard's in-code tests/infra/*.sh glob clause and by an
    # explicit verify-pipeline-paths.txt row. Same reasoning as above — listed
    # because the derivation sees it, not because this is its only coverage.
    tests/infra/run_all.sh
)

# (a-bis) COMPLETENESS SWEEP (task 6296) — assert SET EQUALITY between the
# hard-coded ground truth above and the LIVE plan-leaf set derived from
# verify.sh by derive_plan_leaves (see that helper for why the test derives its
# own rather than asking the guard).
#
# WHY EQUALITY AND NOT CONTAINMENT, and why the hard-coded tier survives.
# Task 6296 observed that restating the leaf list by hand is how the drift it
# was filed for arose: scripts/tree-sitter-freshness.sh became a plan leaf with
# task #5629 (verify.sh emits it as `ensure` and again as `check`) and was
# simply never added here — this file did not mention it AT ALL. But (a)'s own
# rationale above is also right that a derivation-driven loop ALONE goes
# silently VACUOUS, not red, if a future plan-emission refactor breaks the
# extraction. Set equality satisfies both at once and is the reason neither tier
# can be dropped: an empty or broken derivation FAILS equality against a
# hard-coded list and reds immediately, so vacuity is impossible; and a leaf
# REMOVED from verify.sh leaves a stale ground-truth entry, which mere
# containment in either direction would never catch.
#
# The failure message prints a TWO-WAY delta and names the list to edit. A bare
# "sets differ" is what gets a guard of this class disabled rather than fixed.
assert_plan_leaf_ground_truth_complete() {
    local _derived _ground _only_derived _only_ground
    _derived="$(derive_plan_leaves)"
    _ground="$(printf '%s\n' "${_PAIR_E_PLAN_LEAF_GROUND_TRUTH[@]}" | sort -u)"
    [ "$_derived" = "$_ground" ] && return 0

    _only_derived="$(comm -23 <(printf '%s\n' "$_derived") <(printf '%s\n' "$_ground"))"
    _only_ground="$(comm -13 <(printf '%s\n' "$_derived") <(printf '%s\n' "$_ground"))"
    echo "PLAN-LEAF DRIFT: verify.sh's live plan leaves and Pair E (a)'s hard-coded"
    echo "ground truth have diverged (derived $(printf '%s\n' "$_derived" | grep -c .), ground truth $(printf '%s\n' "$_ground" | grep -c .))."
    if [ -n "$_only_derived" ]; then
        echo "  EMITTED BY verify.sh BUT MISSING FROM THE GROUND TRUTH (new plan leaves):"
        printf '    + %s\n' $_only_derived
    fi
    if [ -n "$_only_ground" ]; then
        echo "  IN THE GROUND TRUTH BUT NO LONGER EMITTED (stale entries):"
        printf '    - %s\n' $_only_ground
    fi
    echo "  FIX: update the _PAIR_E_PLAN_LEAF_GROUND_TRUTH array in this file"
    echo "  (tests/infra/test_verify_pipeline_guard.sh, Pair E (a)) to match, adding a"
    echo "  one-line note for each entry saying WHY it is a plan leaf."
    return 1
}
assert "COMPLETENESS: Pair E (a)'s ground truth is SET-EQUAL to verify.sh's live plan leaves" \
    assert_plan_leaf_ground_truth_complete

# THE LOAD-BEARING SWEEP — every leaf verify.sh actually emits is classified
# load-bearing by the guard. This is the assertion task 6296 item (c) asks for.
#
# ORDERING IS LOAD-BEARING: the equality assertion above MUST run BEFORE this
# loop, and must not be moved below it or folded into it. A loop over a silently
# empty derivation asserts nothing while reporting green, which is the exact
# vacuity failure Pair E (a) warns about; equality-against-a-fixed-list run
# FIRST is what licenses the loop to assert anything at all. Do not "tidy" the
# two into one pass. (The iteration-count assertion AFTER the loop is a second,
# independent net over the same property — it catches a loop that was drained
# part-way rather than one that started empty. Two nets, not a duplicate.)
#
# HONESTLY: this loop is a REGRESSION GUARD and was GREEN ON ARRIVAL — all
# thirteen live leaves already measured exit 0 when it was written, because
# the guard derives them automatically. It is not a bug fix, and its value is
# entirely in the next regression, not this commit. That is also why the
# NEGATIVE CONTROL below exists: auto-derivation makes every real leaf
# load-bearing BY CONSTRUCTION, so without a case proving the sweep can still
# say NO, a green loop here would be indistinguishable from a tautology.
#
# EFFICIENCY: each set is captured ONCE and matched per leaf IN-PROCESS, never
# forked per leaf: a --list or a --print-gates run each pay one planner fork.
# The membership test is a pure-bash function for the same reason. The
# `requires-full-gate` calls stay in the loop — they all exit 0 through a
# static clause, which never forks the planner.
#
# CAPTURED WITH `|| true`, NOT BARE, under `set -euo pipefail`. A bare
# `_x="$(...)"` whose command exits non-zero aborts the suite mid-file with no
# PASS/FAIL line at all. Both captures are instead pinned NON-EMPTY by named
# preconditions below, so a broken subcommand reds BY NAME.
_PAIR_E_LIST_CAPTURE=""
_PAIR_E_LIST_CAPTURE="$(bash "$GUARD_SH" --list)" || true
_PAIR_E_GATES_CAPTURE=""
_PAIR_E_GATES_CAPTURE="$(/usr/bin/python3 -I -B "$REPO_ROOT/scripts/verify.py" --print-gates)" || true

# Exact-line membership without a fork. The `*` wildcards are UNQUOTED (glob)
# while the needle is QUOTED, so `$1` is matched LITERALLY — a leaf name
# containing a glob metacharacter cannot turn this into a pattern match. The
# newline sentinels on both sides give `grep -qxF` semantics (whole line),
# which is what keeps `scripts/x.sh` from matching `other/scripts/x.sh`.
_pair_e_list_has() { [[ $'\n'"$_PAIR_E_LIST_CAPTURE"$'\n' == *$'\n'"$1"$'\n'* ]]; }
_pair_e_gates_has() { [[ $'\n'"$_PAIR_E_GATES_CAPTURE"$'\n' == *$'\n'"$1"$'\n'* ]]; }

assert "PRECONDITION: the guard's --list capture is non-empty (if THIS fails, every SWEEP --list assertion below is expected to fail too — fix the subcommand, not the sweep)" \
    test -n "$_PAIR_E_LIST_CAPTURE"

assert "PRECONDITION: verify.py --print-gates' capture is non-empty (if THIS fails, every SWEEP --print-gates assertion below is expected to fail too — run the planner by hand for its error)" \
    test -n "$_PAIR_E_GATES_CAPTURE"

# WHY BOTH SETS ARE CHECKED. --list is the UNION of every clause — the anchor,
# the manifests, doc-sync, the sourced-lib clause, the source-text clause and
# the planner's --print-gates set — so union membership pins none of them on
# its own. The planner's list, checked separately, shows that the route which
# outlives the bash source-text clause already covers every leaf the bash plan
# emits. That is what licensed deleting the guard's bash --print-plan clause
# (S18 κ #9100); the B1 plan-parity members keep the two plans equal until ζ.
_PAIR_E_SWEEP_COUNT=0
while IFS= read -r -u 3 _gate; do
    [ -z "$_gate" ] && continue
    _PAIR_E_SWEEP_COUNT=$((_PAIR_E_SWEEP_COUNT + 1))
    assert_exit "SWEEP: $_gate is load-bearing (derived from verify.sh's plan; exit 0)" 0 \
        run_guard requires-full-gate "$_gate"
    assert "SWEEP: --list includes $_gate (derived plan leaf, union verdict)" \
        _pair_e_list_has "$_gate"
    assert "SWEEP: verify.py --print-gates lists $_gate" \
        _pair_e_gates_has "$_gate"
# THE LEAF LIST IS ON FD 3, AND THE BODY'S STDIN IS /dev/null. Both halves are
# load-bearing; neither is style. `done < <(derive_plan_leaves)` would leave the
# pipe as the loop body's STDIN, and `requires-full-gate` falls back to reading
# paths from stdin when it gets zero positional args — which is why the guard's
# own header tells callers to close stdin with `< /dev/null`. Today the
# non-empty `$_gate` keeps that fallback unreachable, so nothing drains the
# pipe; but a guard change, or any future asserted command in this body that
# reads stdin, would swallow the remaining leaves and the loop would still
# report GREEN with silently fewer assertions. That is the exact vacuity the
# paragraphs above spend their length preventing, so it is closed structurally
# rather than left resting on an argument.
done 3< <(derive_plan_leaves) < /dev/null

# Belt-and-braces against the loop being drained anyway: the iteration count
# must match the ground truth the equality assertion above already pinned. A
# sweep that ran zero or three times instead of thirteen is caught HERE by name
# rather than showing up as a quietly shorter PASS list nobody counts.
assert "NON-VACUITY: the SWEEP iterated once per ground-truth leaf (${#_PAIR_E_PLAN_LEAF_GROUND_TRUTH[@]} expected, $_PAIR_E_SWEEP_COUNT seen)" \
    test "$_PAIR_E_SWEEP_COUNT" -eq "${#_PAIR_E_PLAN_LEAF_GROUND_TRUTH[@]}"

# NEGATIVE CONTROL for the sweep's DISCRIMINATING POWER — the proof that the
# loop above is not a tautology. Auto-derivation makes every REAL leaf
# load-bearing by construction, so a green sweep cannot by itself distinguish
# "the guard covers these thirteen" from "this loop cannot say NO to anything".
#
# WHAT THE PAIR DOES AND DOES NOT SHOW, stated precisely because the obvious
# reading overstates it. The halves are asserted against DIFFERENT verify.sh
# files: the derivation reads a fixture that HAS the new plan line, while the
# guard reads the real verify.sh and the real planner, neither of which has it. Half one shows the derivation grows
# when verify.sh does; half two shows the guard answers NO for a leaf its
# clauses cannot see. The PAIR — not either half — is the control: it shows the
# sweep's two components are INDEPENDENT and CAN disagree, which is the entire
# basis for the loop asserting anything.
#
# Half two does NOT show the guard reasoning about the injected line; it never
# sees it. Taken as a statement about the guard ALONE it is the same property
# the (c) case "PRECISION: scripts/zzz-not-emitted.sh never emitted ->
# fast-path-safe" pins in isolation further down. It is restated here only
# because the pair needs both halves to mean anything.
#
# A MINIMAL SYNTHETIC FIXTURE, not `cp scripts/verify.sh`: derive_plan_leaves
# only GREPS its argument (it never executes it), so copying the ~3k-line real
# file bought nothing and coupled this control to verify.sh's contents. Two
# lines exercise the derivation identically and buy a STRONGER assertion a copy
# could not support — on this fixture the whole derived set is the one injected
# leaf, so exact-set equality also pins that derive_plan_leaves HONOURS its path
# parameter instead of silently falling back to the real tree's default.
_NEGCTL_DIR="$(mktemp -d)"
_TMPDIRS+=("$_NEGCTL_DIR")
_NEGCTL_VERIFY="$_NEGCTL_DIR/verify.sh"
cat > "$_NEGCTL_VERIFY" <<'NEGCTL_FIXTURE_EOF'
# Synthetic plan-emission fixture (task 6296 negative control). Read, never run.
add_tool "./scripts/zzz-unregistered-leaf.sh"
NEGCTL_FIXTURE_EOF

# Checked via a function, not `bash -c`: derive_plan_leaves is a shell function
# of THIS shell and is not exported, so a subshell would not have it. `assert`
# runs its command directly in this shell, so a function works as-is.
_negctl_derivation_sees_new_leaf() {
    [ "$(derive_plan_leaves "$_NEGCTL_VERIFY")" = "scripts/zzz-unregistered-leaf.sh" ]
}
assert "NEGATIVE CONTROL: derive_plan_leaves on the fixture derives EXACTLY the newly-emitted leaf (also pins that the path parameter is honoured)" \
    _negctl_derivation_sees_new_leaf

assert_exit "NEGATIVE CONTROL: the guard, reading the REAL verify.sh and planner, does NOT consider that leaf load-bearing (exit 1)" 1 \
    run_guard requires-full-gate scripts/zzz-unregistered-leaf.sh

# (b) DIFF-SHAPE coverage, mirroring Pair A / Pair D, driven through
# scripts/check-manifold-deps.sh -- an emitted gate that is NOT in any
# manifest today, so each of these is a genuine RED against the pre-step-2
# guard rather than a restatement of an already-covered manifest row.

# INCIDENT-SIM: the ambush shape -- a gate-script-only diff must NOT fast-path.
assert_exit "INCIDENT-SIM: scripts/check-manifold-deps.sh (gate-only diff) -> full gate required (exit 0)" 0 \
    run_guard requires-full-gate scripts/check-manifold-deps.sh

# MIXED: a config-only file alongside an emitted gate still forces the full gate.
assert_exit "MIXED: docs/note.md + scripts/check-manifold-deps.sh -> full gate required (exit 0)" 0 \
    run_guard requires-full-gate docs/note.md scripts/check-manifold-deps.sh

# STDIN form: piped paths (large diffs that would exceed ARG_MAX as argv).
assert_exit "STDIN: emitted gate piped in -> full gate required (exit 0)" 0 \
    bash -c 'printf "docs/x.md\nscripts/check-manifold-deps.sh\n" | bash "$1" requires-full-gate' \
    _ "$GUARD_SH"

# NORMALIZE: a caller-prefixed './' is stripped before the match runs.
assert_exit "NORMALIZE: ./scripts/check-manifold-deps.sh stripped then matched (exit 0)" 0 \
    run_guard requires-full-gate ./scripts/check-manifold-deps.sh

# (c) SELF-HEALING + PRECISION, driven through a synthetic verify.sh via
# REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH -- the same synthetic-injection idiom
# Pair B uses for the sourced-lib clause. Proves the source-text clause (4) is
# a LIVE derivation (a new plan-emitted gate is covered with no manifest edit)
# and that it is surgical (only actually-emitted, directory-qualified paths).
#
# A MINIMAL HEREDOC FIXTURE, as the NEGATIVE CONTROL's: clause 4 only READS
# verify.sh, so the emission-shape lines below are the whole fixture.
_SYNTH_DIR_E="$(mktemp -d)"
_TMPDIRS+=("$_SYNTH_DIR_E")
_SYNTH_VERIFY_E="$_SYNTH_DIR_E/verify.sh"
cat > "$_SYNTH_VERIFY_E" <<'SYNTH_PLAN_LINES_EOF'
# Synthetic plan-emission fixture (Pair E (c)). Read, never run.
add_tool "./scripts/zzz-synthetic-gate.sh"
add_tool "if test -f scripts/zzz-synthetic-guarded.sh; then bash scripts/zzz-synthetic-guarded.sh; fi"
#   add_tool "./scripts/zzz-comment-only-gate.sh"
add_tool "./other/scripts/zzz-nested.sh"
add "./scripts/zzz-bare-add-gate.sh"
add './scripts/zzz-singlequote-gate.sh'
add_tool "./scripts/zzz-right.sha256sums"
add_tool "if test -f tests/zzz-nonscripts-gate.sh; then bash tests/zzz-nonscripts-gate.sh; fi"
_zzz_variable_gate="./scripts/zzz-variable-assembled.sh"
add_tool "$_zzz_variable_gate"
SYNTH_PLAN_LINES_EOF

# PIN (green on arrival): the bare './scripts/<x>.sh' emission shape derives.
assert_exit "SELF-HEALING: zzz-synthetic-gate.sh auto-covered after plan-line injection (exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-synthetic-gate.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# PIN (green on arrival): the guarded 'if test -f …; then bash scripts/<x>.sh; fi'
# shape derives too -- that is the real shape of check_event_inventory.sh and
# test_pm_standardization.sh (grep `test_pm_standardization.sh` in
# scripts/verify.sh), so this pins the exact
# emission form sub-block (a)'s ground truth depends on.
assert_exit "SELF-HEALING: zzz-synthetic-guarded.sh ('if test -f …; then bash …' shape) auto-covered (exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-synthetic-guarded.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# PIN (green on arrival): a sibling never mentioned in ANY plan line stays
# fast-path-safe. Proves the clause flags only actually-emitted gates, not
# every script under scripts/ (mirrors Pair B's PRECISION negative).
assert_exit "PRECISION: scripts/zzz-not-emitted.sh never emitted -> fast-path-safe (exit 1)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-not-emitted.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# PIN (green on arrival): a COMMENTED-OUT add_tool line must not make its path
# load-bearing. Pins the '^[[:space:]]*add(_tool)?' statement anchor -- the same
# hardening clause 3's source-statement grep carries.
assert_exit "PRECISION: scripts/zzz-comment-only-gate.sh in a '#' comment line -> fast-path-safe (exit 1)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-comment-only-gate.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# RED DRIVER (the genuine failure this sub-block exists for): an emitted
# 'other/scripts/zzz-nested.sh' must NOT be mis-derived as the top-level
# 'scripts/zzz-nested.sh'. The extraction has no LEFT path boundary yet, so
# grep -o matches the 'scripts/…' tail of the nested path and wrongly promotes
# an unrelated top-level script to load-bearing. Step-4 adds the boundary.
# (Pair D's (j) unanchored-substring negative is this same property for the
# infra-test glob clause.)
assert_exit "PRECISION: other/scripts/zzz-nested.sh must NOT promote scripts/zzz-nested.sh (exit 1)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-nested.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# --- (c) AMENDMENT cases (reviewer_comprehensive) -------------------------
# Five further EMISSION SHAPES the clause's regex either claims to handle or
# must exclude, none of which the four lines above exercised. Each is injected
# through the same synthetic verify.sh, so none depends on the live tree
# happening to contain the shape today (which is exactly why sub-block (a)'s
# hard-coded ground truth, pinned to today's ten gates, cannot cover them).

# PIN (green on arrival): the BARE `add "..."` emission shape derives, not just
# `add_tool "..."`. This is how scripts/ensure-gui-sidecar-placeholder.sh
# actually reaches the plan (grep `ensure-gui-sidecar-placeholder.sh` in
# scripts/verify.sh), so without this
# case the '(_tool)?' optional group has no direct pin -- only the indirect
# ground-truth entry in (a), which a future refactor of that one gate would
# silently take with it.
assert_exit "SELF-HEALING: bare add \"...\" shape (not add_tool) derives zzz-bare-add-gate.sh (exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-bare-add-gate.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# RED DRIVER: a SINGLE-QUOTED plan line must derive too. The first cut of the
# statement anchor required a literal double quote
# ('^[[:space:]]*add(_tool)?[[:space:]]+"'), so `add './scripts/x.sh'` was
# invisible -- and single quotes are the natural spelling for a literal gate
# invocation that needs no interpolation. verify.sh already emits that shape
# today (grep -E "^\s*add(_tool)? '" scripts/verify.sh — `add 'wait
# "$_VERIFY_NODE_BG_PID"'`), so this
# is a live idiom, not a hypothetical one. The '#'-comment exclusion the clause
# relies on comes from the '^[[:space:]]*add' anchor itself, NOT from the quote
# character, so accepting either quote costs no precision (the comment-only
# case below still passes).
assert_exit "SELF-HEALING: single-quoted add '...' plan line derives zzz-singlequote-gate.sh (exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-singlequote-gate.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# RED DRIVER: the RIGHT path boundary, the mirror of the left one above. The
# character class includes '.', so with no right anchor an emitted
# 'scripts/zzz-right.sha256sums' backtracks to a 'scripts/zzz-right.sh' match
# and promotes an unrelated same-stem script to load-bearing. Conservative in
# polarity (a spurious full gate, never a skipped one) but it is precisely the
# over-match asymmetry the left-boundary comment claims to have closed.
assert_exit "PRECISION: emitted scripts/zzz-right.sha256sums must NOT promote scripts/zzz-right.sh (exit 1)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-right.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# RED DRIVER: an emitted gate OUTSIDE scripts/ is the same ambush class and
# must derive as well. Live instance: tests/sync_comments_test.sh
# (grep `sync_comments_test.sh` in scripts/verify.sh), covered by (a)'s ground
# truth; this synthetic case
# pins the prefix-agnostic property itself, so a future gate under any repo
# directory is covered without another amendment.
assert_exit "SELF-HEALING: non-scripts/ emitted gate tests/zzz-nonscripts-gate.sh derives (exit 0)" 0 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate tests/zzz-nonscripts-gate.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# PIN (green on arrival) — RESIDUAL LIMITATION of the source-text clause,
# asserted rather than closed. Clause 4 reads verify.sh's SOURCE TEXT only, so
# a plan line that names its path through a variable
# (`_cmd="./scripts/x.sh"; add_tool "$_cmd"`) is invisible to it. A step of the
# Python planner is covered another way: its emitter declares its gate path in
# scripts/reify_verify/build.py EMITTERS, and the guard reads that through
# --print-gates (Pair F). ζ deletes clause 4 together with this case.
assert_exit "RESIDUAL LIMITATION: a variable-assembled plan line is invisible to the source-text clause (exit 1; documented, pinned)" 1 \
    bash -c 'REIFY_VERIFY_PIPELINE_GUARD_VERIFY_SH="$1" bash "$2" requires-full-gate scripts/zzz-variable-assembled.sh' \
    _ "$_SYNTH_VERIFY_E" "$GUARD_SH"

# PIN — the 0/1/2 exit contract is CLOSED to new subcommands: whatever joins
# the dispatch (is-registered at task 6857, whatever comes next), a genuinely unknown flag must still be a usage error.
# This is the SINGLE home for that pin — do not add a per-subcommand copy of it
# alongside each new arm; the code path under test is the same `*)` arm.
assert_exit "CONTRACT: an unknown flag exits 2 — the 0/1/2 contract is closed to new subcommands" 2 \
    run_guard --list-bogus

# (d) STDOUT CONTRACT — the merge worker parses the guard's stdout as
# `result=$(...)`, the first matched load-bearing path (see the header's usage
# block). ANY clause diagnostic leaking to stdout corrupts that parse, and the
# leak would be invisible to every exit-code assertion above. The matched-path
# half is Pair F's EXTRA GATE stdout case; this is the exit-1 half, which forks
# the planner and so is where a leak of its output would show.
assert "STDOUT CONTRACT: an exit-1 (fast-path-safe) classification prints NOTHING on stdout" \
    bash -c '_o=$(bash "$1" requires-full-gate docs/note.md) || true; [ -z "$_o" ]' \
    _ "$GUARD_SH"

# (d) MAP-WIRING: this guard's own oracle and static manifest must select this
# test as a per-task fail-fast pole.
#
# MEASURED GAP this closes: select_infra_tests() (grep `^select_infra_tests() {`
# in scripts/verify.sh)
# matches artifact fields by EXACT repo-relative path, and at HEAD fee75336ca
# scripts/verify-pipeline-infra-tests.txt had NO row for either
# scripts/verify-pipeline-guard.sh or scripts/verify-pipeline-paths.txt. The
# nearest row, 'scripts/verify.sh -> tests/infra/test_verify_*.sh', does not
# fire on them. So a guard-only or manifest-only task-scope (--scope
# branch/staged) verify selected ZERO infra poles -- including this task's own
# diff -- and the new emitted-gate derivation clause could regress with no
# fail-fast signal at all until the merge-tier tests/infra/run_all.sh pool.
#
# This is the CHEAP per-task complement to the full-gate route, not a
# substitute for it -- the same two-lever pairing the task-5252 block in
# scripts/verify-pipeline-infra-tests.txt already describes, and the same
# "citing-test subset" cost point as the task-4955 doc-sync rows. This test is
# hermetic (no cargo, no git), so the pole is nearly free.
#
# Matched by GLOB EXPANSION rather than by literal string, so a future
# broadening to e.g. tests/infra/test_verify_pipeline_*.sh still satisfies it.
# Precedent shape: tests/infra/test_target_per_lane_independence.sh:293
# ("verify-pipeline-infra-tests.txt maps <artifact> -> this test") and
# test_warm_lane_gc_sweep.sh block F.

VP_INFRA_MAP="$REPO_ROOT/scripts/verify-pipeline-infra-tests.txt"
_SELF_TEST_PATH="$SCRIPT_DIR/test_verify_pipeline_guard.sh"

# _map_selects_this_test <artifact-path> — mirror select_infra_tests()'s parse
# exactly (same active-row filter, same two-field `read`), then expand each
# matching row's glob under $REPO_ROOT and report success if the expansion
# contains THIS file.
_map_selects_this_test() {
    local _want="$1" _artifact _glob _line _expanded
    [ -f "$VP_INFRA_MAP" ] || return 1
    while IFS= read -r _line; do
        read -r _artifact _glob <<< "$_line"
        [ -n "$_artifact" ] || continue
        [ -n "$_glob" ]     || continue
        [ "$_artifact" = "$_want" ] || continue
        for _expanded in "$REPO_ROOT"/$_glob; do
            [ "$_expanded" = "$_SELF_TEST_PATH" ] && return 0
        done
    done < <(grep -v '^\s*#' "$VP_INFRA_MAP" | grep -v '^\s*$')
    return 1
}

# RED until step-6 adds the two rows.
assert "MAP-WIRING: verify-pipeline-infra-tests.txt maps scripts/verify-pipeline-guard.sh -> this test" \
    _map_selects_this_test scripts/verify-pipeline-guard.sh

assert "MAP-WIRING: verify-pipeline-infra-tests.txt maps scripts/verify-pipeline-paths.txt -> this test" \
    _map_selects_this_test scripts/verify-pipeline-paths.txt

# ---------------------------------------------------------------------------
# Pair F — the planner's --print-gates route (S18 κ #9100; PRD
# docs/prds/v0_6/verify-structured-plan-and-role-table.md D12, B3)
# ---------------------------------------------------------------------------
#
# The guard asks the Python planner for its gate paths and direct inputs
# (`verify.py --print-gates`: every emitter-declared step gate path plus the
# planner's own inputs) and treats each as load-bearing. Fixture printers —
# bash scripts in a scratch dir, run as `bash <it>` through
# REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES — pin what the guard does with what a
# printer says, failure included; REAL TREE pins the default route. That the
# planner's list is complete is test_verify_print_gates.py's subject.

echo ""
echo "-- Pair F: the planner's --print-gates route --"

_PRINTERS_DIR="$(mktemp -d)"
_TMPDIRS+=("$_PRINTERS_DIR")
_PRINT_GATES_FAILED="verify-pipeline-guard.sh: --print-gates failed"
_FULL_GATE_SUFFIX="— requiring the full gate"

# write_printer <name> <body> — write a fixture printer; print its path.
write_printer() {
    printf '%s\n' "$2" > "$_PRINTERS_DIR/$1.sh"
    printf '%s' "$_PRINTERS_DIR/$1.sh"
}

# run_captured <printer> <guard args...> — run the guard reading <printer>'s
# list (an empty <printer> is the default route, the real planner), stdin from
# /dev/null; its exit code, stdout and stderr land in _RC, _OUT and _ERR.
run_captured() {
    local _printer="$1"
    shift
    _RC=0
    REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES="$_printer" bash "$GUARD_SH" "$@" \
        >"$_PRINTERS_DIR/stdout" 2>"$_PRINTERS_DIR/stderr" </dev/null || _RC=$?
    _OUT="$(cat "$_PRINTERS_DIR/stdout")"
    _ERR="$(cat "$_PRINTERS_DIR/stderr")"
}

# EXTRA GATE — a path only the printer names is load-bearing, and only it.
_EXTRA_PRINTER="$(write_printer extra 'echo scripts/zzz-printed-gate.sh; echo scripts/verify.sh')"

run_captured "$_EXTRA_PRINTER" requires-full-gate scripts/zzz-printed-gate.sh
assert "EXTRA GATE: a printed path is load-bearing (exit 0)" test "$_RC" -eq 0
assert "EXTRA GATE: stdout is exactly the printed path" test "$_OUT" = scripts/zzz-printed-gate.sh

run_captured "$_EXTRA_PRINTER" --list
assert "EXTRA GATE: --list exits 0" test "$_RC" -eq 0
assert "EXTRA GATE: --list names the printed path exactly once" \
    test "$(grep -cxF scripts/zzz-printed-gate.sh <<< "$_OUT")" -eq 1

run_captured "$_EXTRA_PRINTER" is-registered scripts/zzz-printed-gate.sh
assert "EXTRA GATE: is-registered exits 0" test "$_RC" -eq 0
assert "EXTRA GATE: is-registered's stderr names the --print-gates clause's match" \
    grep -qF -- "registered via the planner's --print-gates set" <<< "$_ERR"
assert "EXTRA GATE: ...not the failure route" bash -c '[[ $1 != *"--print-gates failed"* ]]' _ "$_ERR"

run_captured "$_EXTRA_PRINTER" requires-full-gate docs/note.md
assert "PRECISION: an unprinted docs/note.md stays fast-path-safe (exit 1)" test "$_RC" -eq 1
assert "PRECISION: that exit 1 prints nothing on stdout" test -z "$_OUT"

# DECOY — a printer that omits a path takes it out of the guard's set: no
# static row covers either path below, so only the planner makes them gates.
_DECOY_PRINTER="$(write_printer decoy 'echo scripts/zzz-decoy.sh')"
assert_exit "DECOY: scripts/gui-vitest-run.sh is fast-path-safe when the printer omits it (no static row; exit 1)" 1 \
    env REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES="$_DECOY_PRINTER" bash "$GUARD_SH" requires-full-gate scripts/gui-vitest-run.sh
assert_exit "DECOY: scripts/reify_verify/plan.py is fast-path-safe when the printer omits it (exit 1)" 1 \
    env REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES="$_DECOY_PRINTER" bash "$GUARD_SH" requires-full-gate scripts/reify_verify/plan.py

# REAL TREE — the default route, the planner itself.
assert_exit "REAL TREE: scripts/gui-vitest-run.sh is load-bearing through --print-gates (exit 0)" 0 \
    run_guard requires-full-gate scripts/gui-vitest-run.sh
assert "REAL TREE: --list names scripts/gui-vitest-run.sh exactly once" \
    test "$(grep -cxF scripts/gui-vitest-run.sh <<< "$_PAIR_E_LIST_CAPTURE")" -eq 1
for _planner_input in scripts/reify_verify/plan.py scripts/verify.py scripts/reify_path_attribution.py; do
    assert_exit "REAL TREE: $_planner_input is load-bearing as a planner input (exit 0)" 0 \
        run_guard requires-full-gate "$_planner_input"
done

# B3 — every path the planner lists is load-bearing. Same fd-3 / stdin-from-
# /dev/null loop shape as the Pair E sweep, for the same reason; the capture is
# Pair E's, pinned non-empty there.
_PAIR_F_SWEEP_COUNT=0
while IFS= read -r -u 3 _printed; do
    [ -z "$_printed" ] && continue
    _PAIR_F_SWEEP_COUNT=$((_PAIR_F_SWEEP_COUNT + 1))
    assert_exit "B3: $_printed (listed by verify.py --print-gates) is load-bearing (exit 0)" 0 \
        run_guard requires-full-gate "$_printed"
done 3<<< "$_PAIR_E_GATES_CAPTURE" < /dev/null
assert "NON-VACUITY: the B3 sweep iterated once per listed path ($(grep -c . <<< "$_PAIR_E_GATES_CAPTURE") expected, $_PAIR_F_SWEEP_COUNT seen)" \
    test "$_PAIR_F_SWEEP_COUNT" -eq "$(grep -c . <<< "$_PAIR_E_GATES_CAPTURE")"

# FAIL CLOSED (PRD D12, fold-verifier V6) — a printer that fails, or prints no
# path, must never make a path fast-path-safe: requires-full-gate answers
# "full gate" for any path, with the reason on stderr. Each subcommand gives
# the answer that claims least, so is-registered answers "not registered".
assert_fails_closed() {
    local _label="$1" _printer="$2" _reason="$3"
    run_captured "$_printer" requires-full-gate docs/note.md
    assert "FAIL CLOSED ($_label): requires-full-gate docs/note.md exits 0" test "$_RC" -eq 0
    assert "FAIL CLOSED ($_label): stdout is empty" test -z "$_OUT"
    assert "FAIL CLOSED ($_label): stderr is exactly the failure line ($_reason)" \
        test "$_ERR" = "$_PRINT_GATES_FAILED ($_reason) $_FULL_GATE_SUFFIX"
}
_EXIT1_PRINTER="$(write_printer exit1 'exit 1')"
assert_fails_closed "printer exits 1" "$_EXIT1_PRINTER" "exit 1"
assert_fails_closed "printer prints nothing" "$(write_printer silent 'exit 0')" "printed no paths"
assert_fails_closed "printer prints only blank lines" "$(write_printer blank "printf '\\n\\n  \\n'")" "printed no paths"

run_captured "$_EXIT1_PRINTER" --list
assert "FAIL CLOSED: --list exits 1 when the printer fails (it cannot print a set it does not have)" test "$_RC" -eq 1
assert "FAIL CLOSED: that --list prints nothing on stdout" test -z "$_OUT"

run_captured "$_EXIT1_PRINTER" is-registered scripts/zzz-unregistered.sh
assert "FAIL CLOSED: is-registered exits 1 when the printer fails (registration cannot be certified)" \
    test "$_RC" -eq 1
assert "FAIL CLOSED: that is-registered prints nothing on stdout" test -z "$_OUT"
assert "FAIL CLOSED: is-registered's stderr is exactly the failure line" \
    test "$_ERR" = "$_PRINT_GATES_FAILED (exit 1) — registration not certified"
run_captured "$_EXIT1_PRINTER" is-registered scripts/verify.sh
assert "FAIL CLOSED: is-registered of a statically registered path still exits 0 (the printer is never consulted)" \
    test "$_RC" -eq 0

# TIMEOUT — a wedged printer is cut by the guard's own bound, and the verdict
# fails closed; the outer `timeout 30` must never be what ends it (124).
_SLEEP_PRINTER="$(write_printer sleeper 'exec sleep 600')"
_TIMEOUT_RC=0
env REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES="$_SLEEP_PRINTER" REIFY_VERIFY_PIPELINE_GUARD_PRINT_GATES_TIMEOUT=2 \
    timeout 30 bash "$GUARD_SH" requires-full-gate docs/note.md \
    >/dev/null 2>"$_PRINTERS_DIR/timeout.stderr" </dev/null || _TIMEOUT_RC=$?
assert "TIMEOUT: a wedged printer fails closed (exit 0, not the outer timeout's 124; got $_TIMEOUT_RC)" \
    test "$_TIMEOUT_RC" -eq 0
assert "TIMEOUT: stderr names the guard's own bound" \
    grep -qF -- "--print-gates failed (timed out after 2s)" "$_PRINTERS_DIR/timeout.stderr"

# LAZY — the printer runs only when every static clause has missed. A marker
# file makes "did the guard fork it?" an observation, not a timing inference.
_LAZY_MARKER="$_PRINTERS_DIR/lazy.marker"
_LAZY_PRINTER="$(write_printer lazy ": > '$_LAZY_MARKER'; echo scripts/verify.sh")"
run_captured "$_LAZY_PRINTER" requires-full-gate scripts/check-manifold-deps.sh
assert "LAZY: a statically matched path is load-bearing (exit 0)" test "$_RC" -eq 0
assert "LAZY: ...and the printer never ran (marker absent)" test ! -e "$_LAZY_MARKER"
run_captured "$_LAZY_PRINTER" requires-full-gate docs/note.md
assert "LAZY: a path every static clause misses is fast-path-safe (exit 1)" test "$_RC" -eq 1
assert "LAZY: ...and the printer ran (marker present)" test -e "$_LAZY_MARKER"

# SCRUB — the planner runs under the guard's REIFY_*/DF_* scrub: verify.py
# exits 64 on a bogus DF_VERIFY_ROLE, so an ambient one reaching it would fail
# the guard closed for every diff.
DF_VERIFY_ROLE=bogus run_captured "" requires-full-gate docs/note.md
assert "SCRUB: an ambient DF_VERIFY_ROLE=bogus leaves docs/note.md fast-path-safe (exit 1)" test "$_RC" -eq 1
assert "SCRUB: ...and the planner did not fail" bash -c '[[ $1 != *"--print-gates failed"* ]]' _ "$_ERR"

test_summary
