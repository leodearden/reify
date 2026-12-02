#!/usr/bin/env bash
# scripts/lib_task_citation.sh — the task-citation grammar, SPOT.
#
# "Does this commit message cite task N?" is a NORMATIVE question across the
# reify/dark-factory seam: dark-factory's reconciliation decides whether a
# branch landed by asking it, and reify's classifiers must answer it the same
# way or the two repos disagree about which branches are phantom-done. This
# file is the ONLY copy of reify's answer.
#
# Consumers (both source this file; neither may re-inline the EREs):
#   scripts/warm-lane-degenerate-ref-check.sh    — landed-vs-degenerate ref
#                                                  classification
#   scripts/task-branch-contamination-sweep.sh   — peer-commit census
#
# DO NOT re-inline any ERE in a consumer. A second copy is the drift this file
# exists to prevent, and tests/infra/test_lib_task_citation.sh fails if one
# reappears.
#
# The grammar — a message cites <id> iff ANY of:
#   * a line of it is `Merge <prefix><id> into …` (grep's `^` is a LINE anchor;
#     see Block B of the test suite for why that is kept);
#   * its SUBJECT is a conventional-commit head citing <id>: `<kind>(<id>)` /
#     `<kind>(<id>:`, or — for a non-empty prefix — `<kind>` followed later in
#     the subject by `<prefix><id>`, where <kind> is dark-factory's closed list.
#     SUBJECT means what git's `%s` means: the first paragraph, its lines
#     joined by single spaces. A caller holding `%B` and a caller holding `%s`
#     therefore get the same verdict;
#   * it carries a `#<id>` reference anywhere,
# each with boundary safety in both directions: task/1 must not match
# "Merge task/10 into main", impl(5) must not match impl(50), and #45 must not
# match #4588.
#
# Relationship to dark-factory — measured, not assumed. dark-factory's
# normative pattern is orchestrator/git_ops.py DEFAULT_COMMIT_CITATION_PATTERN,
# applied to the SUBJECT only (its task 2675). Arm by arm:
#   * merge-subject arm — agrees with DF's `^Merge task/{tid} into `
#     alternative, and with find_merge_marker's unanchored search.
#   * conventional-commit arm — mirrors DF's first alternative, kind list and
#     `[):]` terminator included, for the default prefix `task/` (DF hardcodes
#     `task/` there; this arm takes the caller's prefix, and drops the
#     `…<prefix><id>` alternative for an EMPTY prefix, where it would accept any
#     bare number). It is subject-only for the same reason DF's is: a squash or
#     merge body that LISTS `impl(<id>): …` lines is not a citation. This is the
#     form reify's own commits actually use, so without it the grammar missed
#     ~98% of task commits.
#   * `#<id>` arm — reify-only; DF has no counterpart. Kept because
#     warm-lane-degenerate-ref-check.sh's `landed` verdict rests on it for tips
#     like "feat(selectors): … (#4857, Option B)".
#   * DF's two UNANCHORED paren alternatives, `(#?<id>)` and `(task <id>)`, are
#     deliberately NOT mirrored. DF's own comment on them (task 2870) accepts
#     their collision risk because its landing attribution also requires the
#     citing commit's effect to be present at main HEAD; neither consumer here
#     has such a check, and on reify's history they attribute orchestrator
#     subjects such as "chore: save WIP before warm-lane reclaim (task 1933)"
#     to 1933, and enumerations like "(2)" to task 2.
#
# Purity contract — every function here takes all of its input as explicit
# parameters. No git invocation, no caller global (REPO_DIR, BRANCH_PREFIX_RE
# and friends are passed in, never read), no argv parsing, no `set -e` /
# `pipefail` side effect on a sourcing script, no stdout beyond the documented
# result, and nothing on stderr but the one-line diagnostic of an unknown
# verdict (plus bash's own message when it cannot create a here-string). That
# is what makes this file safe to `source` from anywhere.
#
# The converse of that contract is the reason for the feeding idiom below: this
# file does not set `pipefail`, but every consumer does, so a pipeline's status
# here is the caller's shell option applied to OUR process list. NEVER make a
# `grep -q` the READER of a pipe. `grep -q` exits at its first match, and a
# writer still writing when it goes away dies of SIGPIPE — which `pipefail`
# then promotes into the pipeline's status, turning a MATCH into a non-match.
# The arbiter therefore feeds grep by REDIRECTION (`<<<`), so grep's own
# match/no-match is the verdict and no second process can overrule it. The
# harvest's one pipe is exempt for a checkable reason, not a size guess: its
# reader, `sort`, consumes to EOF, and its writer is a builtin printf of the
# finished set, so there is no SIGPIPE window to lose a citation through.
# Block G of tests/infra/test_lib_task_citation.sh pins this.
#
# A here-string can fail on its own: when bash cannot create it (no free file
# descriptor, or no space for the temp file a large one needs) it skips the
# command and reports status 1, which is grep's "no match". So every `<<<` in
# this file redirects a `{ …; fed=yes; }` group: a failed redirection skips the
# whole group, and a `fed` still `no` afterwards is an unknown verdict, never a
# "no". Not `if ! { …; } <<<…`: bash returns a failed redirection's 1 without
# applying the `!` (bash 5.2.21), so that `if` never fires. The harvest's
# candidate scan has the command-substitution analogue, handled where it
# happens. Block K of tests/infra/test_lib_task_citation.sh drives both under
# `ulimit -n` and `ulimit -f`.
#
# Exports exactly three functions:
#   task_citation_regex_escape  <string>                       -> escaped (stdout)
#   task_citation_message_cites <message> <id> <escaped_prefix> -> exit 0 cites / 1 does not cite / 2 verdict unknown (stderr says why)
#   task_citation_peer_ids      <message> <escaped_prefix>      -> ids (stdout); exit 0 complete set / non-zero set unknown, stdout empty

# Source guard — prevent double-sourcing when two consumers meet in one shell.
if [ "${_REIFY_LIB_TASK_CITATION_SH_SOURCED:-}" = "1" ]; then
    return 0 2>/dev/null || true
fi
_REIFY_LIB_TASK_CITATION_SH_SOURCED=1

# dark-factory DEFAULT_COMMIT_CITATION_PATTERN's conventional-commit kinds,
# verbatim. A closed list, like DF's: an open `[a-z]+` would also accept kinds
# DF does not (verify, review, step-N — ~2% of reify's id-headed subjects),
# and the two repos would then disagree on exactly those commits.
_TASK_CITATION_KINDS='(merge|impl|amend|fix|test|feat|chore|docs|refactor|style|build)'

# task_citation_regex_escape <string>
# Escapes ERE metacharacters in <string> (anything outside [a-zA-Z0-9_]) so it
# can be safely interpolated into a `grep -E` pattern as a literal. Guards the
# merge-subject check below against a caller-supplied branch prefix containing
# regex metacharacters (e.g. "." or "+"), which would otherwise be interpreted
# as regex syntax instead of matched literally. Prints the escaped string with
# no trailing newline.
task_citation_regex_escape() {
    printf '%s' "$1" | sed -e 's/[^a-zA-Z0-9_]/\\&/g'
}

# _task_citation_grep <what> <text> <grep-args...>
# Runs `grep <grep-args...>` over <text> and maps grep's status onto this
# library's: 0 match, 1 no match, and 2 when grep never answered, after one
# stderr line naming <what>. Never answering covers any grep status above 1
# (its own error, a failed spawn, a signal) and a here-string bash could not
# create, which bash would otherwise report as grep's 1. grep's stdout passes
# through untouched, so a `-o` caller gets its matches. Every grep in this
# file goes through here, so none of them can read "grep never answered" as
# "no match".
_task_citation_grep() {
    local what="$1" text="$2" rc=0 fed=no
    shift 2
    { grep "$@" || rc=$?; fed=yes; } <<<"$text"
    if [ "$fed" = no ]; then
        printf 'lib_task_citation: the shell could not feed %s its input; the citation verdict is unknown\n' \
            "$what" >&2
        return 2
    fi
    [ "$rc" -gt 1 ] || return "$rc"
    printf 'lib_task_citation: grep exited %s in %s; the citation verdict is unknown\n' \
        "$rc" "$what" >&2
    return 2
}

# task_citation_message_cites <message> <id> <escaped_prefix>
# Exit 0 if <message> cites task <id> under the grammar documented above, 1 if
# it does not, and 2 if a grep failed or could not be fed its input, so the
# verdict is unknown; the first step that fails decides, and stderr names it.
# Callers must branch on 0 / 1 / other, never on truthiness: a bare `if` reads
# "unknown" as "does not cite". <escaped_prefix> must already have been through
# task_citation_regex_escape.
#
# This function is the single ARBITER of the grammar: task_citation_peer_ids
# below offers it a provably complete candidate set and defers every verdict
# here, so the two can never disagree about what "cites" means. Block F of
# tests/infra/test_lib_task_citation.sh enforces that as set equality, in both
# directions, over a corpus of branch prefixes.
#
# The conventional-commit grep runs under LC_ALL=C: in a UTF-8 locale glibc's
# `[A-Za-z]` also matches letters such as 'é', so the id boundary would
# otherwise depend on the caller's environment.
task_citation_message_cites() {
    local msg="$1" id="$2" prefix_re="$3" line subject="" kind_ref rc fed=no
    rc=0
    _task_citation_grep "the merge arm (id $id)" "$msg" \
        -qE "^Merge ${prefix_re}${id} into " || rc=$?
    [ "$rc" -eq 1 ] || return "$rc"
    { while IFS= read -r line; do
        if [ -z "${line//[[:space:]]/}" ]; then
            [ -z "$subject" ] || break
            continue
        fi
        subject="${subject:+$subject }$line"
    done; fed=yes; } <<<"$msg"
    if [ "$fed" = no ]; then
        printf 'lib_task_citation: the shell could not feed the subject scan (id %s) its input; the citation verdict is unknown\n' \
            "$id" >&2
        return 2
    fi
    kind_ref="\(${id}[):]"
    [ -z "$prefix_re" ] \
        || kind_ref="$kind_ref|.*[^A-Za-z0-9_]${prefix_re}${id}([^A-Za-z0-9_]|\$)"
    rc=0
    LC_ALL=C _task_citation_grep "the conventional-commit arm (id $id)" "$subject" \
        -qE "^${_TASK_CITATION_KINDS}(${kind_ref})" || rc=$?
    [ "$rc" -eq 1 ] || return "$rc"
    _task_citation_grep "the '#<id>' arm (id $id)" "$msg" \
        -qE "(^|[^0-9])#${id}([^0-9]|\$)"
}

# task_citation_peer_ids <message> <escaped_prefix>
# Exit 0: stdout is the COMPLETE set of task ids <message> cites, one per line,
# numerically sorted and de-duplicated, and empty when it cites none. Any
# non-zero: the set is unknown, stdout is empty, and stderr says why. The set
# is collected first and printed only after every candidate has a verdict, so
# an error part-way through cannot let a prefix of the set pass for all of it.
# No id-width restriction — the grammar is digit-boundary-delimited, not
# width-delimited.
#
# Two stages, deliberately: enumerate CANDIDATES, then let
# task_citation_message_cites adjudicate each one. The candidates are every
# SUFFIX of every maximal digit run in the message, which is complete by
# construction: every arm requires a non-digit immediately after the id, so an
# accepted id always ends where its digit run ends. Nothing about a sigil or
# the prefix is consulted to find them, and that is the point — an earlier
# harvest that scanned for `#`, `(` or the prefix lost ids whenever one sigil's
# match swallowed the start of another's (prefix `1/` over "see (1/200)"
# yielded nothing), and before that it fused a digit-bearing prefix onto the
# id. The enumeration cannot do either.
task_citation_peer_ids() {
    local msg="$1" prefix_re="$2" runs rest run i id rc=0
    local -a cited=()
    local -A seen=()
    runs="$(_task_citation_grep 'the candidate scan' "$msg" -oE '[0-9]+')" || rc=$?
    case "$rc" in
        0) ;;
        1) return 0 ;;
        *) return "$rc" ;;
    esac
    # `grep -o` exits 0 only after printing a match, but bash reports a command
    # substitution it could not set up (no free file descriptor) as empty
    # output with status 0, so that pair means the scan never ran.
    if [ -z "$runs" ]; then
        printf 'lib_task_citation: the candidate scan exited 0 with no output; the citation verdict is unknown\n' >&2
        return 2
    fi
    # The walk splits $runs (digits and newlines only) in place instead of
    # reading it from a here-string, so it has no input of its own to lose.
    rest="$runs"
    while [ -n "$rest" ]; do
        run="${rest%%$'\n'*}"
        rest="${rest#"$run"}"
        rest="${rest#$'\n'}"
        for ((i = 0; i < ${#run}; i++)); do
            id="${run:i}"
            [ -z "${seen[$id]:-}" ] || continue
            seen[$id]=1
            rc=0
            task_citation_message_cites "$msg" "$id" "$prefix_re" || rc=$?
            case "$rc" in
                0) cited+=("$id") ;;
                1) ;;
                *) return "$rc" ;;
            esac
        done
    done
    [ "${#cited[@]}" -eq 0 ] || printf '%s\n' "${cited[@]}" | sort -nu
}
