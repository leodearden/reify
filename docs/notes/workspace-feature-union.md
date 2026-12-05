# Workspace feature union: `-p <member>` resolves like `--workspace`

**Task #9761 | 2026-11-05.** Crate: `crates/workspace-feature-union`.
Tool: `scripts/workspace-feature-union.py` (`check` / `generate`). Gate:
`crates/reify-build-utils/tests/workspace_feature_union/`.

## Problem

Under resolver 2, cargo unifies a package's features over the packages a
command *selects*. The warm base is built with `--workspace`, but an agent in
a lane runs `cargo test -p <member>`. That selection can resolve an external
package (serde, syn, tokio, nalgebra, ...) to a feature set the base never
compiled, and every such unit is rebuilt cold in every freshly seeded lane.

Measured by the task on 2026-11-03: a seeded lane's first
`cargo test -p reify-eval --no-run` compiled 81 units, 54 of them external,
in 530-593 s. The side-aware `cargo tree` census on main `0febf2a04f` found
SPLIT variants in 35 of the 37 covered members (only reify-gcode and
reify-spec-conformance had none), over 33 external packages. reify-eval's
host syn resolved without `fold,visit`, which is exactly the task's observed
`syn-fc4fd18d8d7f06bf` feature list.

## Mechanism

`workspace-feature-union` has no code. Its manifest pins each external package
to the features `--workspace` resolves, and every member depends on it, so any
`-p` selection pulls those features in and resolves the same variants.

- **Sides.** Resolver 2 keeps one feature set per side. HOST is
  build-dependencies, proc-macros and everything below them; TARGET is the
  rest. The workspace really has both (serde host `{alloc,..}` vs target
  `{rc,..}`). HOST pins go in `[target.<host>.build-dependencies]` and TARGET
  pins in `[target.<host>.dependencies]`. Merging the sides would push
  target-only crates (tokio, url, nalgebra, ...) into the host graph and
  change every existing host variant, re-colding the base. Keying on the host
  triple keeps the pins away from a wasm build. No build.rs is needed: cargo
  applies a build-dependency's features even when the declaring crate has no
  build script.
- **Coverage.** Every member that is not host-side depends on the union as a
  normal dependency. A host-side member is a build-dependency of another
  member or a proc-macro. Today there are two: reify-build-utils and
  reify-exec-lookup (a build-dependency of tree-sitter-reify); no member
  is a proc-macro. A host-side member must not reach the union, directly or
  through a covered member, because its graph is compiled for the host and
  the union's target pins would become host units there. As a result
  `cargo test -p reify-build-utils` alone stays split.
- **Normal, not dev, pins.** The pins are computed from the dev-active
  resolution (`-e normal,build,dev`) but declared as normal dependencies. So
  `cargo check -p X` and `cargo build -p X`, not just `cargo test -p X`,
  resolve to the base's variants.
- **Base stays valid.** The union re-states what `--workspace` already
  unifies: `--workspace` resolved the same 450 external variants before and
  after the union landed. No external unit in the base is invalidated; only
  workspace crates rehash, once, because each gains a dependency.
- **Engine hash.** reify-eval's normal closure grows, because the union's
  pins are reify-eval's normal deps now:
  `crates/reify-eval/engine_hash_closure.txt` went from 156 to 204 names. The
  union crate has a `WORKSPACE_CRATE_COVERAGE` row Hashed on its `Cargo.toml`,
  since a feature change is invisible to the (name, version) pins.
  Regenerating the union therefore changes `ENGINE_VERSION_HASH`, which is
  the safe direction.

## The invariant and its gate

For every covered member, every external (name, version, side, features)
variant that `-p <m>` compiles, as read from `cargo tree -p <m>`, is one that
`--workspace` compiles. The gate
`real_workspace_resolves_every_member_like_the_workspace` runs
`python3 scripts/workspace-feature-union.py check`. Check first runs
`cargo fetch --locked --target <host>`, which makes no request on a warm cache
and took about 26 s for 492 crates on a cold one (Cold cargo cache), and then
resolves only, with `--frozen`: about 20 s, though 74–81 s on a heavily loaded
host on 2026-11-07, of which parsing was 0.02 s. It runs on every
`crates/*/Cargo.toml` edit, because it lives in reify-build-utils, the crate
`scripts/reify_path_attribution.py` routes manifest edits to. Sides come from a
walk over cargo's deduped tree, and a member printed twice as a root is placed
by cargo's printing rules (Limits, "Side attribution"). `check` also compares
every `-p <m>` unit's profile with `--workspace`'s from build-free unit graphs,
which adds 45-62 s under load (Host profiles). While a HOST-UNION finding
stands, check reports it and compares nothing.

When it reds after a dependency or feature edit:

1. `python3 scripts/workspace-feature-union.py generate` rewrites the marked
   region of `crates/workspace-feature-union/Cargo.toml` to a fixpoint (it
   resolves `--offline`, so it may update `Cargo.lock`).
2. Regenerate the data lines of `crates/reify-eval/engine_hash_closure.txt`
   with the command in its header.

If generate fails part-way, for example because `cargo tree` errors, it
restores the union manifest and `Cargo.lock` as it found them.

An UNCOVERED line names the manifest that needs
`workspace-feature-union.workspace = true`. HOST-UNION is read from
`cargo metadata` workspace edges. It fires on a normal or build edge from a
host-side member to the union or to a covered member, and on any member's
build edge to the union. It is not read from `cargo tree`:
`cargo tree --workspace` prints each member reached on the host side as a
second depth-0 root, textually identical to its target root, and dedupes
`(*)` across roots, so a check derived from the tree depended on the sort
order of member names. Task #9834 reproduced this with real cargo 1.96. A
HOST-UNION line also names the dependency edge to remove and the manifest
that holds it. `--help` explains every finding.

## Probe procedure

Run the probe as a lane's first build, under the verify env
(`RUSTC_WRAPPER=sccache CARGO_INCREMENTAL=0`, the agent's `CARGO_HOME`, empty
`RUSTFLAGS`). The first step, before anything else in the lane and whether or
not you probe at the base commit, is to find the base gen the lane was seeded
from and record it:

```bash
BASE=/home/leo/src/warm-lanes/base
G=$(for g in "$BASE"/target.gen.[0-9]*; do [ -d "$g" ] && [ "$(stat -c %y "$g")" = "$(stat -c %y target)" ] && echo "$g"; done)
echo "$G"   # one gen; empty means target/ is no longer a pristine seed
B=$(cat "$G.basecommit")
find target ! -type d -newer "$G.basecommit" | wc -l   # must print 0: nothing was built since the seed
git status --porcelain --untracked-files=normal --ignored -- tree-sitter-reify/src   # must print nothing: only unmodified tracked files remain
[ -n "$B" ] && printf 'L=%q\nG=%q\nB=%q\n' "$PWD" "$G" "$B" > /tmp/<id>-base.env
```

The lookup works once: it compares `target/`'s own mtime with each gen's, and
the snapshot below changes that mtime. Its `mkdir` does, and so does each
restore's `cp -a`, which gives `target/` the snapshot's mtime. Shell variables
do not survive between Bash calls either, so every later block that needs `$B`
starts with `. /tmp/<id>-base.env`. The `[ -n "$B" ]` guard stops a mistaken
re-run from overwriting a good file. `L` is the lane's path: `/tmp` is shared by
every lane, so the base-commit block stops on a file another lane wrote. Give
each lane its own `<id>`. Then probe:

```bash
{ uptime; git rev-parse HEAD; } > /tmp/<id>.ctx
/usr/bin/time -v cargo test -p reify-eval --no-run > /tmp/<id>.log 2>&1; echo rc=$?
grep -E '^ +Compiling ' /tmp/<id>.log | grep -vc ' (/'   # external units
grep -E '^ +Compiling ' /tmp/<id>.log | grep -c ' (/'    # workspace units
```

For `cargo clippy`, count `Checking` lines as well as `Compiling` lines, and
pass the base's arguments, `-- -D warnings` (the clippy leaf in
`scripts/verify.sh`). Without them `CLIPPY_ARGS` differs from the base's, which
dirties workspace units: 30 were rebuilt instead of 21 or 22 (see Tree-sitter
share).

Probing at the base commit gives a zero-delta first build, one with no
workspace file or directory newer than the seed's base. Do it before the arm B
copy below. The lines that run before every probe keep that state, and end with
the directory check again, so it is proven at the probe, not only here.
The arm B copy is generated from the checked-out `grammar.js`, so a copy made at
HEAD describes HEAD's grammar, not the base's. The base-commit block reads `$B`
from `/tmp/<id>-base.env`, so it also works after the snapshot.

```bash
. /tmp/<id>-base.env
[ "$L" = "$PWD" ] || { echo "base.env records lane $L, not $PWD: stop" >&2; exit 1; }
git diff --name-only --no-renames "$B" HEAD > /tmp/<id>-D.lst   # both names of a rename
git checkout --detach "$B"
# The checkout rewrote the paths in D. Give each one that still exists the mtime the seed gives it at $B:
while IFS= read -r f; do [ -e "$f" ] && touch -h -d 2020-01-01T00:00:00 "$f"; done < /tmp/<id>-D.lst
# The checkout also bumped every directory that holds or held a path of D. The seed stamps directories too (its find
# has no -type f), and reify-eval's build script watches directories, so stamp them all back:
find . -mindepth 1 \( -path ./target -o -path ./.git -o -path ./.task \) -prune -o -type d -exec touch -h -d 2020-01-01T00:00:00 {} +
# Then touch to now the paths of D that the seed's env!() relink touches. The regex is read from the seed; the
# case pattern restates the seed's `find`, which matches absolute paths, so it tests "$PWD/$f".
RE=$(sed -n "s/^ *_ENV_PATH_MACRO_RE='\(.*\)'$/\1/p" scripts/seed-warm-lane.sh)
echo "${RE:-relink rule not found in scripts/seed-warm-lane.sh: stop}"
relink_sources() {
  [ -n "$RE" ] || { echo 'relink rule not found in scripts/seed-warm-lane.sh' >&2; return 1; }
  while IFS= read -r f; do
    case "$PWD/$f" in
      */tests/*.rs|*/benches/*.rs) [ -f "$f" ] && [ ! -L "$f" ] && grep -qE "$RE" "$f" && printf '%s\n' "$f" ;;
    esac
  done
}
relink_sources < /tmp/<id>-D.lst | xargs -r -d '\n' touch --
git diff --name-only "$B"   # must print nothing
git ls-files | relink_sources | LC_ALL=C sort > /tmp/<id>-relink.lst
# A dispatch rebase after the seed also rewrote files outside D: $B's content, a fresh mtime. Stamp back each tracked
# file newer than 2020-01-02 that is no relink source and has no skip-worktree flag (.mcp.json has one), if it equals $B:
git ls-files -v | sed -n 's/^H //p' | LC_ALL=C sort > /tmp/<id>-tracked.lst
find . \( -path ./target -o -path ./.git -o -path ./.task \) -prune -o -type f -newermt 2020-01-02 -printf '%P\n' |
  LC_ALL=C sort | LC_ALL=C comm -23 - /tmp/<id>-relink.lst | LC_ALL=C comm -12 - /tmp/<id>-tracked.lst |
  while IFS= read -r f; do git diff --quiet "$B" -- "$f" && touch -h -d 2020-01-01T00:00:00 "$f"; done
# Check the whole tree both ways: every relink source at $B against every file newer than 2020-01-02.
find . \( -path ./target -o -path ./.git -o -path ./.task \) -prune -o -type f -newermt 2020-01-02 -printf '%P\n' |
  LC_ALL=C sort | LC_ALL=C comm -3 - /tmp/<id>-relink.lst
# must print only incidentals such as .mcp.json, unindented; an indented line is a relink source still at 2020
find . -mindepth 1 \( -path ./target -o -path ./.git -o -path ./.task \) -prune -o -type d -newermt 2020-01-02 -print
# must print nothing
```

The directory lines matter because git bumps the mtime of every directory that
holds a file it rewrites, and reify-eval's build script watches directories: a
bumped `crates/reify-kernel-gmsh/src` reran it, and with it reify-eval's lib and
the crates that link that lib, in probe D1 (Host profiles).

The stamp-back step after the relink exists because the dispatch can run
`git rebase main` in a lane after the seed. That rewrites every file that
differs between the commit the seed stamped and main's tip, and a file outside
D among them has `$B`'s content but a fresh mtime, so the file check lists it.
In `_lane-10` that was 64 files (Tree-sitter re-probe after #9896).

After the last probe, return with `git checkout <task branch>`, which rewrites
the delta with fresh mtimes, the state the seed gives a branch's HEAD. An
orchestrator restart runs `git rebase main` in the lane and moves a detached
HEAD to main's tip; if one lands mid-run, run the base-commit block again and
restore `target/`. The block recomputes the delta against the new HEAD (main's
tip) and re-applies the re-stamp and the relink.

To take several first builds in one lane, snapshot the seeded `target/` before
the first probe and restore it before each later one. Without the restore,
each later probe reuses the workspace units the earlier ones built, so only the
first is a first build. Keep the snapshot inside `target/`: `/target` is
gitignored, and `--reflink=always` needs the lane's own filesystem (`/tmp` may
be another). `cp -a` keeps the nanosecond mtimes that cargo's fingerprints
compare, and the listing check proves each copy:

```bash
S=target/.pristine; mkdir "$S"
for e in target/* target/.[!.]*; do [ "$e" = "$S" ] || cp -a --reflink=always "$e" "$S/"; done
(cd "$S" && find . ! -type d -printf '%P\t%T@\t%s\n' | LC_ALL=C sort) > /tmp/<id>-seed.lst
check() { (cd target && find . -path ./.pristine -prune -o ! -type d -printf '%P\t%T@\t%s\n' | LC_ALL=C sort) | cmp - /tmp/<id>-seed.lst; }
check; echo "snapshot-matches rc=$?"   # must be 0 before the first probe

# before every later probe:
find target -mindepth 1 -maxdepth 1 ! -name .pristine -exec rm -rf {} +
cp -a --reflink=always "$S"/. target/
check; echo "restored-matches rc=$?"   # must be 0 before probing

# after any arm B copy, immediately before every probe, the first included (arm B: see below):
git clean -Xfd -- tree-sitter-reify/src && touch -h -d 2020-01-01T00:00:00 tree-sitter-reify/src   # the clean bumps the directory; a seed has it at 2020-01-01
git status --porcelain --untracked-files=normal --ignored -- tree-sitter-reify/src   # must print nothing: only unmodified tracked files remain
find . -mindepth 1 \( -path ./target -o -path ./.git -o -path ./.task \) -prune -o -type d -newermt 2020-01-02 -print   # must print nothing: the last line before every probe
```

The `git clean` line deletes the gitignored generated sources under
`tree-sitter-reify/src`, which a fresh seed lacks and the first probe recreates
(see the tree-sitter paragraph under Measurements). It runs before the first
probe too: the arm B copy below generates the same files, so an arm A probe that
comes first, after the copy, would start with them present instead of from the
fresh-seed state. It names no files. `-X` removes only ignored files, so the set
is whatever the ignore rules match there, chiefly the root `.gitignore`'s
"Tree-sitter generated" block, which owns the generated outputs. The acquire's
`git clean -xfd -e target` deletes those same files. A new output of
`tree-sitter generate` is covered as soon as that block lists it.

For a base gen built after #9896, files under `tree-sitter-reify/src` do not
affect the build, and its stamps attest only `grammar.js` and `src/scanner.c`.
The reset line, arm B and its stamp check matter only for older gens; they stay
here as the recipe behind the measurements below.

The generated sources live outside `target/`, so restoring `target/` does not
restore their absence, and the listing check does not see them. The
`git status` line does. It prints nothing only when the directory holds nothing
but unmodified tracked files, which is what a fresh seed has: `??` marks an
untracked file that no ignore rule matches, `!!` an ignored file that is still
there, and `M` a modified tracked file. `-X` leaves a `??` file alone, but the
acquire's `-x` deletes it. A new `tree-sitter generate` output that the block
does not list yet is one. `--untracked-files=normal` stops a
`status.showUntrackedFiles=no` in user config from hiding the `??` lines.
Remove `target/.pristine` after the last probe.

When the clean deletes something it bumps the mtime of `tree-sitter-reify/src`
itself, so the clean line stamps that directory back to the seed's 2020-01-01.
The `find` line is the base-commit block's directory check, run again as the
last line before every probe: whatever ran since (the generator, the clean, the
arm B copy), no directory may be newer than the seed's stamp.

To exclude the tree-sitter share, probe in arm B of the Tree-sitter share
subsection: the generated sources present and back-dated to 2020-01-01, so the
build script stays Fresh. Make the copy once, before the first probe. It holds
the same files the reset line removes, chosen by the same ignore rules:

```bash
bash scripts/tree-sitter-generate.sh   # about 5 s: tree-sitter generate only, no cargo
git status --porcelain --untracked-files=all -- tree-sitter-reify/src   # must print nothing: the generator touched only ignored files
git status --porcelain --untracked-files=all --ignored -- tree-sitter-reify/src | LC_ALL=C sort > /tmp/<id>-tsgen.lst   # what every restore below must reproduce
mkdir /tmp/<id>-tsgen
(cd tree-sitter-reify/src && git ls-files -z -oi --exclude-standard --directory . | xargs -0 cp -a -t /tmp/<id>-tsgen/)
find /tmp/<id>-tsgen -exec touch -h -d 2020-01-01T00:00:00 {} +   # the root too: the copy below puts its mtime on tree-sitter-reify/src
bash scripts/tree-sitter-freshness.sh --print-fingerprint > /tmp/<id>-fp.txt
for s in target/debug/build/tree-sitter-reify-*/out/tree_sitter_inputs.stamp; do cmp -s "$s" /tmp/<id>-fp.txt && echo "match $s" || echo "DIFF $s"; done
```

Every stamp must match: that proves the directory holds the bytes the seeded
archive was compiled from. A DIFF means the generated or compiled inputs differ
from the base's: `grammar.js`, `scanner.c`, or the tree-sitter CLI that wrote
`parser.c` and its headers, which `scripts/tree-sitter-generate.sh` does not
pin. Arm B would then link bytes its sources do not describe. Probing at the
base commit cures the first two. Remove `/tmp/<id>-tsgen`, run the base-commit
block, then repeat this block. A DIFF that survives that points to the CLI, and
then the copy cannot be proven identical to the base's inputs, so arm B is not
valid in this lane. Before every arm B probe, the first included, keep the
`git clean` line above first and its `find` line last, and replace only the
`git status` line between them, which would list the copy:

```bash
cp -a /tmp/<id>-tsgen/. tree-sitter-reify/src/
git status --porcelain --untracked-files=all --ignored -- tree-sitter-reify/src | LC_ALL=C sort | cmp - /tmp/<id>-tsgen.lst; echo "tsgen-matches rc=$?"   # must be 0 before probing
```

`cp -a <root>/. <dir>/` also copies the root's own mtime onto `<dir>`, which is
why the back-date above includes the root: with `-mindepth 1` the root keeps the
time it was filled, and the copy leaves `tree-sitter-reify/src` newer than the
seed's stamp. The `tsgen-matches` check does not see mtimes. The `find` line
does.

The clean removes the directory's ignored files first, so the copy is not laid
over what an earlier arm A build left there, and no ignored file but the copy
remains. The check passes only when the directory holds unmodified tracked
files plus exactly the files the generator wrote: any `??`, `M` or extra `!!`
line breaks the match, and so does a missing `!!` line (the `git status`
paragraph above says what each marker means). The list is recorded in the copy
block from the directory itself, right after the generator ran, not from the
copy: a list built from the copy would lose a file the copy dropped, and the
check would pass. The stamp check hashes the directory's files, not the copy's,
so only this check proves that the copy holds every file the generator wrote.
The copy block's status line without `--ignored` must print nothing, so that
the list holds `!!` lines only. `--untracked-files=all` makes the list and the
check list each file in the ignored `tree_sitter/` directory instead of the
directory alone, so a file missing from it breaks the match. Like `normal` in
the arm A line, it also stops a `status.showUntrackedFiles=no` in user config
from hiding the `??` lines.

## Measurements

The `before` and `after` rows come from lane `_lane-50`, acquired at 07:05.
Its `target/` carries base `target.gen.618`'s mtime to the nanosecond
(basecommit `735214893919`). gen.619 was published at 07:30, after the
acquire. The `post-landing` rows come from a second lane, described below.

| Probe | HEAD | Base | Units (external + workspace) | Wall | Load avg (start → end) |
|---|---|---|---|---|---|
| before: `test -p reify-eval --no-run` | `0febf2a04f` (main) | gen.618 | 54 + 27 | 10:08.89 | 70/81/117 → 128/170/154 |
| after: `test -p reify-eval --no-run` | `e6770239e8` (wired) | gen.618 | **0** + 30 | 5:33.83 | 77/139/156 → 135/122/139 |
| after: `test -p reify-expr --no-run` | `e6770239e8` | gen.618 | **0** + 10 | 1:44.28 | 265/143/136 → 341/225/167 |
| after: `test -p reify-compiler --no-run` | `e6770239e8` | gen.618 | **0** + 9 | 3:09.23 | 341/225/167 → 90/159/152 |
| after: `clippy -p reify-eval --all-targets` | `e6770239e8` | gen.618 | **0** + 30 | 2:37.12 | 90/159/152 → 82/125/140 |
| post-landing: `test -p reify-eval --no-run` | `363d090775` | gen.623 | **0** + 23 | 3:34.02 | 59/103/146 → 90/96/134 |
| post-landing: `test -p reify-expr --no-run` | `363d090775` | gen.623 | **0** + 12 | 2:18.99 | 312/171/139 → 400/275/183 |
| post-landing: `test -p reify-compiler --no-run` | `363d090775` | gen.623 | **0** + 17 | 2:54.25 | 92/182/170 → 113/154/162 |
| post-landing: `clippy -p reify-eval --all-targets` | `363d090775` | gen.623 | **0** + 30 | 2:18.34 | 108/149/158 → 56/114/144 |

The task's own clippy measurement before the union was 40 external + 29
workspace units. Among the `before` and `after` rows, only the reify-eval rows
are first builds. The later `after` rows reuse the workspace units the
reify-eval after-probe built. The zero externals cannot come from the
before-probe either: the units it built are the split variants, which `-p` no
longer resolves.

These after-walls are pre-landing and over-count workspace units: every
member rehashes against the gen.618 base until the merge-verify lane refreshes
the base with this change. The `post-landing` rows above are the re-probe in a
lane seeded from the refreshed base (#9824).

The `post-landing` rows come from lane `_lane-1`, checked out at 07:19 and
seeded at 07:23. Its `target/` carried base `target.gen.623`'s mtime to the
nanosecond (basecommit `8326547b31`, which contains the union merge
`33578e66f4`), and nothing had been built since. gen.624 was published at
07:53, after the seed. Unlike the later `after` rows, each `post-landing` row
is a first build: the probes followed the several-probes recipe in Probe
procedure, and `target/` matched the seed's (path, mtime, size) listing of
90,105 non-directory entries when each probe started. HEAD differs from the
basecommit in `crates/reify-test-support/src/values.rs` and in one
reify-stdlib integration test, which no probe builds.

All four probes built zero external units. The reify-eval first build that
cost 54 external + 27 workspace units before the union now costs 0 + 23, in
3:34.02 against 10:08.89 (the host load differs, so walls are indicative
only). Clippy, 40 + 29 before the union by the task's own measurement, is
0 + 30. Against the pre-landing `after` rows, which the caveat above says
over-count workspace units, reify-eval fell from 30 to 23 and clippy stayed
at 30. The clippy workspace counts depend on the command's arguments: see the
`CLIPPY_ARGS` paragraph under Tree-sitter share.

What remains is workspace units, which the union does not cover. Observed:
tree-sitter-reify, reify-test-support and seven more units (reify-ast,
reify-compiler, reify-config, reify-expr, reify-ir, reify-stdlib,
reify-syntax) are rebuilt in all four probes; reify-core is rebuilt under
`-p reify-expr` and in the clippy probe, not under `-p reify-eval` or
`-p reify-compiler`.

One contributor is visible in the sources. tree-sitter-reify's generated
sources are gitignored (root `.gitignore`, "Tree-sitter generated"), so the
acquire's `git clean -xfd -e target` deletes them: a fresh seed has no
`parser.c`, `grammar.json` or `node-types.json`, none of the three headers in
`src/tree_sitter/`, and neither stamp. `build.rs` emits `rerun-if-changed` for
`src/parser.c` and those headers, and runs `tree-sitter generate` when an
output is missing, so a fresh lane's first build reruns the script and
rebuilds tree-sitter-reify. By manifest edges that rebuild reaches
reify-syntax (tree-sitter-reify's only dependent) and, among the nine,
reify-syntax's normal dependents reify-compiler and reify-test-support: with
tree-sitter-reify itself, four of the nine. In these probes it does not reach
reify-ast, reify-config, reify-ir or reify-stdlib, and it reaches reify-expr
only under `-p reify-expr`, through that package's dev-dependencies. That is the
reach by manifest edges. The next subsection measures it: a first build pays
only for tree-sitter-reify itself, and the reach shows in the next invocation.
Since #9896 this trigger is gone: `build.rs` generates into `$OUT_DIR/src`
and watches only `grammar.js`, `src/scanner.c`, `build_support.rs` and the
tree-sitter CLI, so the acquire's `git clean` no longer reaches the build
(Limits, Tree-sitter regeneration). The tree-sitter rebuild itself outlived it
in a freshly seeded lane's verify. verify.sh's `tree-sitter-freshness.sh
ensure` preflight still forced it, because base gens carried dormant run dirs
stamped before #9896 and the seed's rewind of `grammar.js` defeats the ledger's
mtime witness. The #9896 re-probe below ran cargo directly and skipped that
preflight. #10168 evicts those dirs at promote (PRD
warm-lane-pool-cow-seeding.md §9.5 inv.16).

Hypothesis, not isolated by these probes: once tree-sitter regeneration is
excluded (next subsection), the workspace units that remain are the union of
what two contributors rebuild, each with the downstream rebuild it triggers: the
seed's `env!()`/build-dir invalidation, and workspace-member feature splits.
A unit either one dirties is built once, so the counts do not add, and the
tree-sitter share measured in the next subsection holds only with the other
contributors present. Member features (#9825) measures the split share with
the generated sources both absent and present, and finds a further
contributor: build scripts that `-p` compiles as new unit variants, whose
cause Host profiles measures (fixed by #9884).

### Tree-sitter share (#9862)

Lane `_lane-52`, 2026-11-06 22:52 to 2026-11-07 00:34 UTC. Its `target/` carried
base `target.gen.625`'s mtime to the nanosecond (`09:31:02.634473980`, built
under `_merge-verify`, basecommit `35a914623f`), and no file under it was newer
than the `.basecommit` stamp. The lane's HEAD, `3cee7ab20d`, differs from the
basecommit in 41 files, among them `crates/reify-core`, so a probe at HEAD would
rebuild every reify-core dependent in both arms and hide the cascade. The probes
therefore ran at the basecommit, as in Probing at the base commit: of the 41
files the checkout rewrote, 32 were re-stamped to 2020-01-01 and 4 `env!()` test
sources were left at now, and 5 files that exist only at HEAD were gone. The
lane then matched the seed's model exactly. The last row below, arm B's
`-- -D warnings` clippy, was taken after an orchestrator restart (00:18:44 UTC)
moved the detached HEAD to main's tip. The zero-delta state was re-established:
the basecommit was checked out again and the 53 files that differ from main's
tip re-stamped (37 to 2020-01-01, 5 `env!()` test sources left at now, 11 files
gone), `target/` was restored, and the lane was verified against the seed's
model again.

That model covers files only. Both checkouts re-stamped files, and directory
mtimes were not restored (the file-only re-stamp predates the directory stamp in
Probing at the base commit; see probe D1 in Host profiles). Every directory
whose entries the checkout changed kept the checkout's mtime, so zero delta in
this subsection means files, and reify-eval's build-script run may also have
been dirty through the directories its build script watches.

Arm A is a fresh lane as it is today: the eight generated sources absent. Arm B
has them present and back-dated to 2020-01-01, as in the arm B recipe under
Probe procedure: generated at the basecommit by
`scripts/tree-sitter-generate.sh` (4.76 s), then
`scripts/tree-sitter-freshness.sh --print-fingerprint` compared with the
`out/tree_sitter_inputs.stamp` of the four seeded build-script run dirs that
hold one. All four stamps are identical to each other and to the fingerprint, so
arm B links the bytes the base's archive was compiled from. A minus B, the units
arm A builds that arm B does not, is the tree-sitter share, measured with the
other contributors present; B is what they rebuild. Every probe started from the
same seeded `target/`, restored from a reflink snapshot (90,107 non-directory
entries, matched before every run); the arm that ran first alternated between
probes, and each restore took 1:06 to 10:25.

| Probe | HEAD | Base | Units (external + workspace) | Wall | Load avg (start → end) |
|---|---|---|---|---|---|
| A: `test -p reify-eval --no-run` | `35a914623f` | gen.625 | **0** + 23 | 3:57.23 | 197/231/194 → 180/184/181 |
| A, 2nd run: same command, nothing restored | `35a914623f` | gen.625 | **0** + 8 | 1:30.44 | 111/165/175 → 92/146/167 |
| B: `test -p reify-eval --no-run` | `35a914623f` | gen.625 | **0** + 22 | 3:33.02 | 74/130/157 → 169/144/156 |
| B, 2nd run: same command, nothing restored | `35a914623f` | gen.625 | **0** + 0 | 0:04.75 | 121/134/152 → 119/134/152 |
| A: `test -p reify-expr --no-run` | `35a914623f` | gen.625 | **0** + 12 | 1:21.31 | 468/293/202 → 230/262/199 |
| B: `test -p reify-expr --no-run` | `35a914623f` | gen.625 | **0** + 11 | 1:59.63 | 118/129/141 → 176/143/145 |
| A: `test -p reify-compiler --no-run` | `35a914623f` | gen.625 | **0** + 17 | 2:00.38 | 82/188/180 → 140/169/173 |
| B: `test -p reify-compiler --no-run` | `35a914623f` | gen.625 | **0** + 16 | 1:18.75 | 100/174/181 → 77/149/172 |
| A: `clippy -p reify-eval --all-targets` | `35a914623f` | gen.625 | **0** + 30 | 1:04.43 | 159/213/175 → 104/188/168 |
| B: `clippy -p reify-eval --all-targets` | `35a914623f` | gen.625 | **0** + 30 | 6:19.62 | 105/116/143 → 95/106/130 |
| A: `clippy -p reify-eval --all-targets -- -D warnings` | `35a914623f` | gen.625 | **0** + 22 | 0:59.32 | 54/110/142 → 59/102/137 |
| B: `clippy -p reify-eval --all-targets -- -D warnings` | `35a914623f` | gen.625 | **0** + 21 | 1:43.89 | 317/219/165 → 157/191/160 |

All twelve runs exited 0 and built zero external units. In the three `test`
probes and in the clippy probe whose arguments match the base's, arm A builds
exactly one workspace unit more than arm B, `tree-sitter-reify`: 23 against 22,
12 against 11, 17 against 16, 22 against 21. That unit is the whole first-build
share. Its cost is the build-script run: in the `-- -D warnings` pair,
`--timings` gives arm A 4.34 s for the run (`tree-sitter generate`, then the
`parser.c` compile) and 0.09 s for the check unit, against 0.0 s for both in arm
B, and reify-syntax's check started 0.01 s after the unit finished. At zero
delta arm A reproduces the unit counts of all four `post-landing` rows (23, 12,
17 and 30), and reify-test-support rebuilds in arm B, so the `values.rs`
difference between the `post-landing` probes' HEAD and their basecommit is not
needed to explain it.

The second invocation shows the cascade. After arm A's first `-p reify-eval`
build, the same command with nothing changed compiled 8 workspace units again,
in 1:30.44: tree-sitter-reify and its dependents reify-syntax, reify-compiler,
reify-test-support, reify-doc-build, reify-eval, reify-mesh-morph and
reify-runtime. That is the "one bounded extra run" that `build.rs` names as the
cost of watching its outputs. Arm B's second invocation compiled nothing, in
4.75 s. The seven dependents also rebuild in arm B's first build, which is why a
first build is charged for tree-sitter-reify alone today; once the other
contributors are gone, it would pay for all eight.

Arm B still builds 22, 11, 16 and 21 workspace units. Seven are common to all
four arm-B probes (reify-ast, reify-compiler, reify-expr, reify-ir,
reify-stdlib, reify-syntax and reify-test-support), and 25 distinct units appear
across them. These are what the seed's `env!()`/build-dir invalidation and
#9825's workspace-member feature splits must explain; this measurement does not
attribute them between the two. Member features (#9825) attributes the
`-p reify-eval` 22: 9 to the splits its probe C closes, and 13 to
reify-git-env's split and to the build-script variants of Host profiles (fixed
by #9884), with the dependents they reach by normal edges.

The walls compare nothing across arms. The plain clippy pair builds the same 30
units in both arms, in 1:04.43 and 6:19.62, and the load average at the start of
the two runs of a pair differs by up to 6x (317 against 54). sccache is on, as
in the verify env, so a later run of a pair can also hit units an earlier run
cached; its hit counts were not recorded. The unit counts and the `--timings`
durations are the result.

The plain `clippy -p reify-eval --all-targets` rows cannot separate the arms:
both build the same 30 units, tree-sitter-reify included. The base's clippy runs
with `-- -D warnings` (`scripts/verify.sh`), which sets `CLIPPY_ARGS`, and the
plain command does not. A re-run of arm B with
`CARGO_LOG=cargo::core::compiler::fingerprint=info` (4:19.00, 30 units again)
gives the dirty reason for the tree-sitter-reify build script's compile unit:
`ChangedEnv { var: "CLIPPY_ARGS", previous:
Some("-D__CLIPPY_HACKERY__warnings__CLIPPY_HACKERY__"), current: Some("") }`.
Its run unit and the lib check are dirty only through their dependency. In the
arm B run itself the generated sources were not regenerated: `parser.c`,
`grammar.json`, `node-types.json` and both stamps still carried 2020-01-01
afterwards. The `post-landing` clippy row above used the plain command too, and
at a two-file delta from its basecommit it is comparable with these arms: its 30
workspace units are 8 to 9 more than the 22 and 21 that the base's arguments
leave in arms A and B. The `after` clippy row cannot be read that way: it ran
against gen.618 before the union reached the base, when every member rehashes,
so its 30 units are not separable into a `CLIPPY_ARGS` part and a rehash part.

### Tree-sitter re-probe after #9896 (#10046)

These runs call cargo directly, so they skip verify.sh's
`tree-sitter-freshness.sh ensure` preflight, which in a freshly seeded lane
still forced the tree-sitter rebuild until #10168.

Lane `_lane-10`, 2026-11-17 14:27 to 14:45 UTC. Its `target/` carried base
`target.gen.643`'s mtime to the nanosecond (`12:56:44.495479464`, built under
`_merge-verify`, basecommit `cb24012c60`), and no file under it was newer than
the `.basecommit` stamp. gen.643 is the first gen whose basecommit contains
#9896's merge `d176b5ddfd`. Every run used the verify env, as in Probe
procedure, and every capture carries
`CARGO_LOG=cargo::core::compiler::fingerprint=info`, so the log names each
non-Fresh unit with its reason, and a unit it does not name was Fresh. Each
pair is one `cargo test -p reify-eval --no-run` run twice with nothing changed
between the runs. Before #9896 the second run compiled 8 units, tree-sitter-reify
and the dependents it reaches (Tree-sitter share, "A, 2nd run").

Probe (1) is a fresh lane at zero delta. HEAD `202e206e6f`, main's tip, differs
from the basecommit in 13 files, among them `crates/reify-eval/src/modal_ops.rs`.
So probe (1) ran at the basecommit, as in Probing at the base commit, with the
directory stamp and without the tree-sitter reset line or arm B, which the
procedure keeps for older gens. The block's file check failed at first. Besides
`.mcp.json` it listed 64 tracked files that the dispatch's `git rebase main`
had rewritten at 14:14, after the seed, moving the branch from `48f6c7710b` to
`202e206e6f`. Their content equalled the basecommit's, and the block then
re-stamped only the basecommit-to-HEAD delta, so they were re-stamped to
2020-01-01 by hand. The block's stamp-back step now does this.
The lane then matched the seed's model, files and directories. A reflink
snapshot of `target/` (69,437 non-directory entries) matched the seed's listing
and was never restored: HEAD did not move during either pair.

Probe (2) replays the reset the merge worker gives `_merge-verify` before each
verify (dark-factory `GitOps.reset_persistent_merge_worktree`):
`git reset --hard 202e206e6f`, then `git clean -xfd -e target`, with `-e .task`
added to keep the task's plan. It ran in `_lane-10` after probe (1), on the
`target/` that probe (1) built in place, with no re-stamp. The reset rewrote the
delta's files and left 8 directories newer than the seed's stamp, and the clean
removed `scripts/__pycache__/`. This is not a run in `_merge-verify`. A task
agent is sandboxed to its own lane, and refresh-warm-base copies
`_merge-verify`'s `target/` into the next base gen. Two things still differ.
`_merge-verify`'s `target/` also holds the `--workspace` variants its verify
builds. And the replay covers only the reset and the two cargo runs, not
`scripts/verify.sh`'s non-cargo leaves (`tree-sitter-generate.sh`,
`tree-sitter-freshness.sh ensure`, the infra tests), which run between cargo
invocations in `_merge-verify` and can bump a watched input's mtime. The delta
changes one reify-eval source, `modal_ops.rs`, plus test,
script and docs files that `-p reify-eval` does not build.

| Probe | HEAD | Base | Units (external + workspace) | Wall | Load avg (start → end) |
|---|---|---|---|---|---|
| (1) run 1: `test -p reify-eval --no-run`, fresh lane, zero delta | `cb24012c60` | gen.643 | **0** + 15 | 6:56.36 | 118/181/161 → 212/211/182 |
| (1) run 2: same command, nothing changed | `cb24012c60` | gen.643 | **0** + **0** | 0:14.27 | 182/204/180 → 160/198/178 |
| (2) run 1: same command after the replayed reset | `202e206e6f` | gen.643 | **0** + 4 | 4:42.84 | 122/177/173 → 214/186/176 |
| (2) run 2: same command, nothing changed | `202e206e6f` | gen.643 | **0** + **0** | 0:06.91 | 205/185/176 → 190/182/175 |

All four runs exited 0. Both second runs compiled no unit, and their
fingerprint logs are empty. The walls are indicative only: the host load was
over 100 throughout.

Probe (1) run 1 compiled 15 workspace units: reify-compiler,
reify-compute-contract, reify-constraints, reify-doc-build, reify-eval,
reify-expr, reify-git-env, reify-kernel-gmsh, reify-kernel-occt,
reify-kernel-openvdb, reify-mesh-morph, reify-runtime, reify-solver-elastic,
reify-stdlib and reify-test-support. Its log names 256 non-Fresh units, and
every one is `failed to read .../.fingerprint/...`, a unit hash the base never
had:

- the lib of each of the 15;
- the build-script compile and run of reify-kernel-gmsh and of
  reify-kernel-openvdb;
- reify-eval's lib unit test and its 236 `tests/*.rs` targets.

None is dirty, so no unit was rebuilt for a changed input. This measurement does
not attribute them among the other contributors. The log never names
tree-sitter-reify or reify-syntax, so all their units were Fresh, and that
includes tree-sitter-reify's build-script run. The seed reflinked the run dirs
and relocated their paths to `_lane-10`, and the `OUT_DIR` state they hold
stayed valid there. After both pairs, no file under any
`target/*/build/tree-sitter-reify-*` dir was newer than the gen's `.basecommit`
stamp, so the script was never re-invoked, and `tree-sitter-reify/src` still
held only its tracked files.

Probe (2) run 1 compiled 4 workspace units: reify-eval, reify-test-support,
reify-mesh-morph and reify-runtime. The delta explains all four. Of the 241
non-Fresh units in its log, reify-eval's lib is `StaleItem(ChangedFile)`, stale
`crates/reify-eval/src/modal_ops.rs` against its `dep-lib-reify_eval`. The other
240 are `StaleDepFingerprint` on that lib: reify-eval's lib unit test and 236
`tests/*.rs` targets, and the libs of reify-test-support, reify-mesh-morph and
reify-runtime. The log names no build-script unit. It does not name
tree-sitter-reify, reify-syntax or reify-compiler either, and nothing upstream of
reify-eval changed.

The real `_merge-verify` was read, not written, at 15:02:30 UTC. Its HEAD was
still `cb24012c60`, its last verify attempt (`target/reify-verify-attempt.json`)
was stamped 12:27:51Z, and no `tree-sitter-reify-*` run dir had been invoked
after 12:09:26. So no merge verify had run there since gen.643's own.

The run dirs `_merge-verify` holds show the build script re-run without
regenerating, with `tree-sitter-reify/` byte-identical throughout. The three run
dirs that hold a generation stamp were invoked at 2026-11-17 06:30:31 (release,
`02cc16f2…`), 11:40:25 and 12:09:26 (debug, `867156fd…` and `e66a76b4…`), and
their `generation_key.stamp` files are from 2026-11-16, 17:11 to 17:16. The key
stamp is rewritten after every generation, so none of these runs regenerated.
The lane's reflog places the two debug invocations in
gen.643's verify at `cb24012c60`, checked out at 11:39:51 from `48f6c7710b`,
which contains `d176b5ddfd` and is identical under `tree-sitter-reify/`. The
release invocation falls under the 05:35:53 reset to `40b1ebb59f`, which also
contains #9896 and is identical there. `grammar.js` reads 12:09:25.125 with a
clean `git status`, 1.4 s before `e66a76b4…`'s invocation (12:09:26.507). That
run rewrote the archive (12:09:31) and did not regenerate. So a watched input's
mtime was bumped mid-verify with its bytes unchanged. The bump was not a
`tree-sitter-freshness.sh ensure` force. A force touches `src/scanner.c` as well,
and the script's header says the ledger "is written only AFTER the touch", yet
`scanner.c`, `target/.tree-sitter-freshness.ledger` and the ledger's mtime
witness all still read 2026-11-16 17:11:41.

`867156fd…` and `02cc16f2…` were invoked before that mtime. By cargo's
`rerun-if-changed` mtime rule, the next `_merge-verify` build of those units was
therefore expected to re-run the script, recompile the archive and rebuild
tree-sitter-reify's dependents there. Read-only in `_merge-verify` on
2026-11-23 (HEAD `cdc3588e74`), that re-run is confirmed: `867156fd…` was
re-invoked at 2026-11-19 23:26:35 and `02cc16f2…` at 2026-11-20 00:10:35, both
after the 12:09:25 bump. It is a confirmed re-run, not one attributed to the
bump alone. Main also changed `tree-sitter-reify/` in that window (#9236's
`grammar.js` content, 2026-11-17 17:32, and #10139's `build.rs`, 2026-11-19), and
an `ensure` force touched `src/scanner.c` and the ledger at 2026-11-17 21:57:42.
Each of those alone re-runs the script. Why those two dirs themselves reran
without regenerating is not attributed. A watched input rewritten with
unchanged bytes, a changed `src/scanner.c` or `build_support.rs`, a
`rerun-if-env-changed` variable or a rebuilt build-script compile unit would
each do it.

The bump repeated on 2026-11-22 in `_merge-verify`. `grammar.js` read
19:01:58.714 with a clean `git status`. Run dir `c09265fc…` was invoked at
19:01:59.286, 0.57 s later, and its archive was rewritten at 19:02:00.434. Its
`generation_key.stamp` still read 2026-11-20, so the script re-ran and
recompiled without regenerating. `src/scanner.c`, the ledger and its mtime
witness still read 2026-11-17 21:57:42, so no `ensure` force was involved.

Which cases of `tests/infra/test_tree_sitter_pipeline.sh` move a watched input
was measured in the `_lane-14` task lane on 2026-11-23. The runner's per-case
guard (#10144) compares the exact mtimes of the lane's `grammar.js`,
`src/scanner.c`, `build.rs` and `build_support.rs` before each case and after
its cleanup. Over the full suite it failed exactly two cases, and only for
`grammar.js`: `test_build_rs_stamps_a_real_manifest_on_a_shasum_only_host`
(2020-01-01 to 07:43:23.756) and `test_build_rs_watches_all_compiled_inputs`
(to 07:43:34.856). Each `touch`ed the real `grammar.js` and ran
`cargo check -p tree-sitter-reify` into the lane's own `target/`, and the new
run dir's `output` was written 0.40 s after the second touch.

Hypothesis: the `_merge-verify` bumps of 2026-11-17 and 2026-11-22 were these
two cases, run there by the `run_all.sh` leaf. The shape is the same: a bump
with a clean `git status`, then a build-script run less than a second later.
Nothing read-only in `_merge-verify` shows which leaf ran.

The fix (#10144): both cases now build a fixture crate in its own target dir,
and the runner fails any case that moves the mtime of the lane's four build
inputs. In the same lane the full suite took 5:13 before the two cases were
rehomed onto fixture crates and 3:30 after, with every case passing and the
four mtimes and the lane's `tree-sitter-reify-*` run dirs unchanged by the run.
The fix stops these two cases' bumps; whether the bumps in `_merge-verify` end
is for its next verify to show. It does not reset `_merge-verify`'s current
`grammar.js` mtime, so the run dirs invoked before it there (debug `b0bba017…`
at 2026-11-22 18:34:43, release `327d47f8…` at 18:38:56) are expected to re-run
once on the next build.

Fresh lanes do not see it: the seed stamps `grammar.js` back to 2020-01-01,
whatever mtime `_merge-verify` left, and probe (1) measured tree-sitter-reify's
build-script run Fresh in such a lane. Probe (1) skipped verify.sh's `ensure`
preflight, though, and in such a lane that preflight forced the rebuild anyway,
over the base's dormant pre-#9896 run dirs, until #10168 evicted them at
promote.

### Cold build

Every row above is a warm-lane build. The cold cost is
`cargo build -p reify-core --locked --offline --timings`, run on 2026-11-06
with sccache off and an empty target directory per tree: on main just before
the union (`7f0bdbdf3e`), then on `363d090775` plus this note, back to back.

| Tree | Units (external + workspace) | Wall | reify-core start offset | Load avg (start → end) |
|---|---|---|---|---|
| `7f0bdbdf3e` (before the union) | 9 + 1 | 1:03.63 | 61.29 s | 153/304/239 → 158/277/234 |
| `363d090775` (with the union) | 99 + 2 | 2:55.88 | 174.08 s | 158/277/234 → 107/209/216 |

The union started at 174.05 s, when nalgebra's metadata became ready, behind
serde_derive (a proc-macro, usable only once fully built), serde, num-complex
and simba. The host was loaded, so walls and offsets are indicative only:
serde_derive started 63 s after its last dependency finished.

### Cold cargo cache (#10003)

Measured on 2026-11-16 in lane `_lane-28` at base `a3d5da91ce`, with cargo
1.96.0, before check fetched anything. Each run used an empty `CARGO_HOME` and,
for the compiles, a scratch `CARGO_TARGET_DIR`:

- A: `cargo metadata --frozen --no-deps` exited 0, so it needs no registry.
  `cargo tree --frozen --workspace -e normal,build,dev -f '{p}|{f}' --charset ascii --target x86_64-unknown-linux-gnu`
  exited 101 with "no matching package named `serde` found".
- C: the narrowed, online
  `cargo test -p reify-build-utils --test workspace_feature_union --no-run`
  exited 0 in 2:27 and downloaded 26 crates (registry cache 5.7 MB; the index
  took 46 MB, because resolving against `Cargo.lock` reads the whole
  lockfile's index).
- D: the gate,
  `cargo test --frozen -p reify-build-utils --test workspace_feature_union real_workspace_resolves_every_member_like_the_workspace`,
  then failed. The script exited 2 at its first resolution,
  `cargo tree --frozen --workspace`, with "failed to download `ahash v0.8.12`",
  caused by "attempting to make an HTTP request, but --frozen was specified".
  The panic text blamed a member split.
- E: `cargo fetch --locked --target x86_64-unknown-linux-gnu` exited 0 in
  26.0 s, downloaded 492 crates (registry cache 47 MB) and left `Cargo.lock`
  unchanged.
- F: the same fetch again, with `CARGO_HTTP_PROXY` and `HTTPS_PROXY` pointed at
  a dead port, exited 0 in 2.76 s. A warm fetch makes no request.
- G: the gate then passed in 84.4 s, the full check including the
  `--unit-graph` profile pass.

`cargo tree` and `cargo test --unit-graph` need the `.crate` of every package
reachable from the selection, not just its index entry. A narrowed verify
(`--scope branch`, with `-p` on check, clippy and nextest) downloads only the
selected crates' closure, so a lane's cache can be warm enough to compile the
gate and too cold for the gate to resolve.

Decision: check fetches first, with `cargo fetch --locked --target <host>`,
after the HOST-UNION early return and before any `cargo tree` or unit graph.
`--locked` keeps `Cargo.lock` unwritten. The host fetch also covers the
target-less unit graphs, which are host builds (G). HOST-UNION is read from
`cargo metadata --no-deps` alone (A), so an unreachable registry cannot hide
it. A host with no network and a cold cache is exit 2 naming
`cargo fetch --locked`, and the gate's failure text says that is not a
finding; it is never skipped. `generate` does not fetch: it resolves
`--offline` so that a manifest edit may update `Cargo.lock`, which
`cargo fetch --locked` would refuse.

The stub-cargo tests in `crates/reify-build-utils/tests/workspace_feature_union/main.rs`
pin this with a cold-cache model copied from D:
`check_gives_a_cold_cargo_cache_the_verdict_a_warm_one_gets`,
`check_exits_2_naming_cargo_fetch_when_the_registry_is_unreachable` and
`check_reports_a_host_union_finding_without_fetching`.

To re-run the real measurement, use a scratch directory of your own, never the
lane's `target/` (another `CARGO_HOME` changes dependency metadata hashes and
fills it with duplicate artifacts):

```sh
M=/tmp/<task-id>-cold-cache; rm -rf "$M"; mkdir -p "$M/cargo-home" "$M/target"
export CARGO_HOME="$M/cargo-home" CARGO_TARGET_DIR="$M/target"
cargo test -p reify-build-utils --test workspace_feature_union --no-run
cargo test --frozen -p reify-build-utils --test workspace_feature_union \
  real_workspace_resolves_every_member_like_the_workspace -- --exact
rm -rf "$M"
```

The first command is online and took about 2.5 min (C). The second must pass.

## Member features (#9825)

The union pins external packages only. A workspace member's own features can
also resolve wider under `--workspace` than under `-p`, from two sources:

- every member's dev-dependencies, which `--workspace` activates for all
  members at once, the self-dev-dep pattern included;
- normal dependencies of members outside the selection's closure: reify-lsp
  enabled reify-ast's and reify-ir's `serde` before #9825 deleted both features.

A `-p` build then compiles that member as a variant the base never built, and
rebuilds every member that reaches it. The union cannot pin a member, because
the union depending on a member would be a dependency cycle. Instead, `check`
prints one advisory line per such variant, naming every selection that
resolves it:

    MEMBER-SPLIT reify-stdlib v0.1.0 (target): -p resolves {} under reify-cli, ...; --workspace resolves {test-support}

The lines never fail the check, and `generate` ignores them.

### Census

Resolve-only, on `8c9f190b81`; no manifest changed between it and
`42f524d798`. Each selection was resolved with
`cargo tree --frozen -e normal,build,dev -f '{p}|{f}' --target x86_64-unknown-linux-gnu --charset ascii`
and parsed with the script's side-aware parser, member packages kept. It
reproduces the nine `-p reify-eval` rows of #9825's task text exactly:

| Member | `-p reify-eval` | `--workspace` |
|---|---|---|
| reify-ast | none | serde |
| reify-ir | none | serde |
| reify-compiler | none | test-support |
| reify-stdlib | none | test-support |
| reify-git-env | none | test-utils |
| reify-kernel-gmsh | mesh-morph | mesh-morph, stub_register |
| reify-kernel-occt | none | mesh-morph, test-fixtures |
| reify-kernel-openvdb | test-fixtures | stub_register, test-fixtures |
| reify-solver-elastic | none | linear-solve-fault-injection |

Over the 37 covered `-p` selections:

- 31 selections split, with 211 (selection, member) split pairs over 16
  distinct members;
- 341 members are affected, summed over the selections: split, or reaching a
  split member by normal or build lib edges;
- under `-p reify-eval`, 21 of the 30 members in its closure are affected.

`python3 scripts/workspace-feature-union.py check` reproduces the pairs from
its MEMBER-SPLIT lines: before the serde change below, 19 lines naming 211
pairs, 31 selections and 16 members.

### Probes

Each probe is a first build of `cargo test -p reify-eval --no-run` in lane
`_lane-24`, from a `target/` seeded from base `target.gen.625` (basecommit
`35a914623f`), under the verify env (`RUSTC_WRAPPER=sccache`,
`CARGO_INCREMENTAL=0`, `CARGO_HOME=/tmp/reify-agent-cargo-home`, `RUSTFLAGS`
unset), following Probe procedure. A and B ran at `8c9f190b81` with the two
crate-source files that differ from the basecommit set back to its content at
the seed's 2020-01-01 mtime. B and C close every split that `--features` can
name:

    --features reify-ast/serde,reify-ir/serde,reify-compiler/test-support,reify-stdlib/test-support,reify-kernel-gmsh/stub_register,reify-kernel-occt/mesh-morph,reify-kernel-occt/test-fixtures,reify-kernel-openvdb/stub_register,reify-solver-elastic/linear-solve-fault-injection

`reify-git-env/test-utils` cannot be named, because reify-git-env is not a
direct dependency of reify-eval, so it stays split in B and C.

| Probe | HEAD | Base | Units (external + workspace) | Wall | Load avg (start → end) |
|---|---|---|---|---|---|
| A: generated sources absent, no `--features` (2026-11-06) | `8c9f190b81` | gen.625 | **0** + 23 | 5:47.30 | 78/112/138 → 154/133/137 |
| B: generated sources absent, `--features` (2026-11-06) | `8c9f190b81` | gen.625 | **0** + 15 | 5:35.96 | 92/118/130 → 290/178/147 |
| C: generated sources present, `--features` (2026-11-07) | `35a914623f` | gen.625 | **0** + 13 | 5:47.89 | 491.99/294.48/211.81 → 297.40/298.14/239.20 |

A and B match a fresh lane today, which has no tree-sitter generated sources.
C used the arm B branch of Probe procedure. After `git checkout --detach
35a914623f`, the 60 existing delta files were re-stamped to 2020-01-01, the 6
that match the seed's `env!()` relink rule were left at now, and the 13
HEAD-only files were gone. `git diff --name-only 35a914623f` then printed
nothing, and the 233 files newer than 2020-01-02 were all under `tests/` or
`benches/`, except `.mcp.json`. Directory mtimes were not restored (the
re-stamp covered files only; probe D1 in Host profiles): every directory whose
entries the checkout changed kept the checkout's mtime, so C's reify-eval
build-script run may also have been dirty through the ones its build script
watches. Host profiles reads C's rebuilt set on that footing. The generated
sources came from `scripts/tree-sitter-generate.sh` at the basecommit,
back-dated, and all four seeded `tree_sitter_inputs.stamp` files matched
`tree-sitter-freshness.sh --print-fingerprint`.

With #9862's arm B (Tree-sitter share: generated sources present, no
`--features`, same base and command), the four probes form a 2x2 of workspace
units:

| | splits present | splits closed |
|---|---|---|
| generated sources absent | 23 (A) | 15 (B) |
| generated sources present | 22 (#9862 arm B) | 13 (C) |

The split-only units:

- With the sources absent, A − B = 8: reify-ast, reify-constraints,
  reify-expr, reify-geometry, reify-ir, reify-kernel-manifold,
  reify-shell-extract and reify-stdlib.
- With the sources present, 22 − 13 = 9: those 8 plus reify-syntax.
  Hypothesis on the set: #9862 does not list its full arm B set, but its
  count is A's 23 minus tree-sitter-reify, which #9862 measured as the whole
  arm A − arm B difference.
- B − C is tree-sitter-reify and reify-syntax.

C's 13 are reify-compiler, reify-compute-contract, reify-config,
reify-doc-build, reify-eval, reify-git-env, reify-kernel-gmsh,
reify-kernel-occt, reify-kernel-openvdb, reify-mesh-morph, reify-runtime,
reify-solver-elastic and reify-test-support. Apart from reify-git-env, which
is still split, they rebuild through four build scripts (reify-kernel-gmsh,
-occt, -openvdb and reify-solver-elastic) that `-p` compiled as new unit
variants, because their host reify-build-utils dependency got another
debuginfo level (Host profiles, fixed by #9884), and through the normal edges
that reach them. The edges come from the manifests: reify-config
normal-depends on the three kernels, reify-compiler on reify-config,
reify-test-support, reify-doc-build, reify-runtime and reify-mesh-morph on
reify-compiler, reify-compute-contract on reify-solver-elastic, and reify-eval
on them. The seed's `env!()` touches land only on `tests/` and `benches/`
sources (the relink rule in `scripts/seed-warm-lane.sh`), so they dirty test
targets, not lib units.

reify-eval rebuilds in every probe. In these probes closing every split saved
CPU, not the long pole, because the build-script variants still rebuilt
reify-eval. #9884 removed their profile cause (Host profiles); the kernels'
accepted member-feature splits still make a plain `-p reify-eval` build them
as feature variants. The walls (5:36 to 5:48 under very different load) are
indicative only.

### Decision

| Class | Features | Decision |
|---|---|---|
| (a) serde vocabulary | reify-core, reify-ast and reify-ir `serde` | **Closed** |
| (b) test-only API | `test-support`, `test-utils`, `test-fixtures`, `testing`, `containment-doubles`, `eval-helpers`, reify-kernel-gmsh/-occt `mesh-morph` | Accepted |
| (c) semantic | `stub_register`, `linear-solve-fault-injection`, `test-instrumentation` | Accepted |

- **(a) Closed.** reify-core's `serde` is default-on, and reify-ast's and
  reify-ir's pass-through `serde` features are deleted, with reify-ast's
  optional serde dependency. Every shipped binary already enabled all three,
  as `cargo tree -e normal` shows for reify-cli, reify-gui and
  `reify-gui --features gui`; the ast and ir features gated no code. reify-core
  keeps an opt-out feature instead of unconditional derives, because those
  would rewrite 149 `cfg(feature = "serde")` sites, 145 of them in
  `crates/reify-core/src/diagnostics.rs`, a file many tasks append to. No
  member sets `default-features = false` on reify-core.
  Effect, from the trial on `8c9f190b81`: 211 → 146 split pairs, 341 → 212
  summed affected members, and `-p reify-eval` affected 21 → 15. It saves 5
  of the 8 split-only units with the sources absent (reify-ast, reify-ir,
  reify-geometry, reify-kernel-manifold and reify-shell-extract), and 6 of the
  9 with them present. The sixth is reify-syntax, whose normal dependencies
  are only reify-core, reify-ast, tree-sitter and tree-sitter-reify; that is
  derived from manifest edges, not probed. On this branch `check` reports 146
  pairs over 26 selections and 13 members.
  Side effect: `cargo test -p reify-core` now runs its serde wire-form tests,
  which ran only under the workspace gate before.
- **(b) Accepted.** Enabling these uniformly would compile into production
  the test API the manifests hide on purpose, and the `dep:` features grow
  dependency graphs.
- **(c) Accepted.** They change behaviour (kernel routing, fault injection,
  instrumentation) and are never enabled in production.
- **Generated dev-dependency pins in each dependent: rejected.** After the
  serde change they would take 146 pins across about 31 manifests, and each
  pin activates a feature the pinning crate does not use, which #7124's
  `feature_activation_liveness` gate refuses for its registered pairs. The
  `dep:` features (reify-test-support `containment-doubles`/`eval-helpers`,
  reify-kernel-occt `mesh-morph`) would put reify-expr, reify-eval and
  reify-mesh-morph into low crates' test graphs, so an edit to reify-eval
  would rebuild `cargo test -p reify-syntax`. The payoff is at most 9 of 22
  units in CPU (probe C against #9862's arm B), with no long-pole gain at the
  time, when the build-script variants of Host profiles (fixed since by
  #9884) still rebuilt reify-eval.
- **Advisory MEMBER-SPLIT reporting: adopted.** Failing on the accepted
  splits would red the gate permanently.
- **reify-stdlib `test-support`: removed** by #9230, which deleted the
  feature, the two test shims it exposed and the self-pull dev-dependency
  that enabled it. The registry seam test now drives only public API, and the
  private dispatch paths are tested in-crate. After the deletion,
  `python3 scripts/workspace-feature-union.py check` printed no
  MEMBER-SPLIT line for reify-stdlib and reported OK with 15 advisory
  MEMBER-SPLIT lines, naming reify-compiler, reify-eval, reify-git-env,
  reify-kernel-gmsh (2 lines), reify-kernel-manifold, reify-kernel-occt,
  reify-kernel-openvdb (2), reify-lsp, reify-mcp, reify-mesh-morph,
  reify-solver-elastic and reify-test-support (2).

Landing cost: the reify-core, reify-ast and reify-ir member variants change,
so the base rehashes every workspace unit once. External units are unchanged:
`check` stays OK with the same `--workspace` external variant set, so the
union and `crates/reify-eval/engine_hash_closure.txt` need no regeneration.

The gate `real_workspace_resolves_the_serde_vocabulary_crates_like_the_workspace`
reds when a MEMBER-SPLIT line names reify-core, reify-ast or reify-ir, for
example after an opt-out or a re-added non-default pass-through. Remedy: a
feature every shipped binary enables is default-on, or is not a feature.

MEMBER-SPLIT reads the same side-aware walk as SPLIT (#9873).

## Host profiles (#9884)

The union pins features; it cannot pin a profile. When the profile leaves a
host unit's debuginfo unset (a build script, a proc-macro, or a dependency of
either), cargo defers it: the unit keeps the profile's level only if the same
graph also holds a runtime unit of that package with identical features, and
is weakened to 0 otherwise. A host unit's profile, and with it the metadata
hash of every unit that depends on it, therefore depends on the selection.
`cargo test --workspace` builds reify-build-utils' own tests, so its host lib
keeps debuginfo 2 there, while `-p reify-eval` builds it at 0. Every build
script that links reify-build-utils (reify-kernel-gmsh, -occt and -openvdb,
reify-solver-elastic, reify-config, reify-eval, reify-mesh-morph, ...) then
gets a new metadata hash under `-p`, and a fresh lane compiles it as a new
unit variant. These are not reruns of the seeded units; the seed is not
involved.

Evidence:

- First session: lane `_lane-33`, a pristine seed of base `target.gen.625`
  (basecommit `35a914623f`), HEAD `0e6e461088`, verify env
  (`RUSTC_WRAPPER=sccache`, `CARGO_INCREMENTAL=0`,
  `CARGO_HOME=/tmp/reify-agent-cargo-home`, `RUSTFLAGS` unset).
  `CARGO_LOG=cargo::core::compiler::fingerprint=info cargo test -p reify-eval --no-run --features <probe B list>`
  logged `failed to read .../.fingerprint/<crate>-<hash>/...` for every
  build-script compile and run unit of gmsh, occt, openvdb and solver-elastic:
  a hash the base never had, not a dirty reason. In the seeded fingerprint
  JSON the new gmsh build-script unit matches the base's `--workspace`
  variant in features and profile; its one dependency, the host
  reify-build-utils lib, does not: same features, another debuginfo level.
- Re-measurement: HEAD `e821a27dda`, cargo 1.96.0, a scratch
  `CARGO_TARGET_DIR`, build-free unit graphs. 25 of the 37 covered members
  split. 22 split only through the host reify_build_utils lib (debuginfo 0
  against 2, features identical); `-p reify-compute-contract` adds the toml
  chain (toml 0.8.2, toml_edit, toml_datetime, serde_spanned, winnow),
  `-p reify-config` adds rustc-hash, and `-p reify-gui` adds byteorder and
  fnv. With the stanza below: 0 of 37.
- The gate at implementation: lane `_lane-33`, verify env, at the commit
  "feat(9884): workspace-feature-union check reports PROFILE-SPLIT from cargo
  test --unit-graph". `check` printed 33 PROFILE-SPLIT lines without the
  stanza, the 25 reify_build_utils lines and 8 for the external units above,
  and none with it.

The probe compares unit identity across selections without building, in about
a second per selection, and writes only `.rustc_info.json` into the scratch
dir:

    RUSTC_BOOTSTRAP=1 CARGO_TARGET_DIR=<scratch> cargo test <selection> --no-run --frozen --unit-graph -Z unstable-options

Without `--target` every unit's platform is null, so a package's host copy
and its runtime copy share one key and differ only in profile: compare each
key's set of profiles, not one profile per key.

Decision: `[profile.dev.build-override] debug = false` in the workspace
`Cargo.toml`. An explicit setting replaces the deferral, so every host unit
gets the same level under every selection, and `false` is what cargo already
picks for every host unit no runtime unit shares. `profile.test` inherits it,
`[profile.dev.package."*"]` sets no `debug`, and release builds are
unaffected. Not taken:

- a per-package `debug` pin for reify-build-utils: it covers one instance and
  needs a hand-kept list that every new build-dependency escapes, and the
  toml chain, rustc-hash, byteorder and fnv are already others;
- `debug = 2`: it re-hashes as well, and makes every build script and
  proc-macro heavier for good.

Landing cost, from `--workspace` unit graphs taken before and after the stanza
at implementation: 1,326 → 1,368 units, so every cold `--workspace` graph
holds 42 more host-only units, and 1,283 of the 1,368 change recursive
signature, so they re-hash once. The first build after landing, the merge
verify included, is effectively cold; the base then refreshes. #9825 landed a
whole-workspace re-hash on the same terms.

The gate: `check` prints `PROFILE-SPLIT <m> <pkg_id> <target> (<mode>)` for
every unit `-p <covered member>` compiles under a key (package, target, mode,
features, platform) that `--workspace` also compiles, at a profile
`--workspace` never compiles that key to, and lists only the fields that
differ. A key `--workspace` never compiles is a feature split, already
reported as SPLIT or MEMBER-SPLIT, so it is not compared again.
`-p reify-build-utils`, the host-side member, stays exempt, as it is for
features: with the stanza in place it still compiles 3 units whose key
`--workspace` compiles to another profile, quote's lib and build-script run
and hashbrown 0.17.1 (re-measured at implementation). The 38 unit graphs took
45-62 s sequentially under load average 95-130.
`real_workspace_resolves_every_member_like_the_workspace`, the gate test,
holds the invariant; a PROFILE-SPLIT line reds it like any other finding.

The gate compares each unit's own profile, not its dependency edges, so it is
a lower bound on hash identity. When `--workspace` compiles one key at two
profiles, a host copy and a runtime copy, a `-p` unit can carry the right
profile and still link the other copy of a dependency than `--workspace`'s
unit does: every unit passes, yet the dependent gets a new hash. With the
stanza every host unit compiles at debuginfo 0 and every runtime unit at 2, so
a unit's profile names its copy, a host copy links only host copies, and the
case does not arise today.

The unit graph is the gate's evidence: a unit's metadata hash is a function of
what the graph shows (package, target, mode, features, profile and its
dependencies' identities) plus rustc and the target, which are equal across
selections. A compile-level check needs a base gen built with the stanza. A
first build in a lane seeded from gen.625, which predates it, re-hashes the
host graph and measures nothing about the fix. gen.642 (basecommit
`2eebd70872`) contains it: the stanza's commit `30c0171d4a` is an ancestor of
that basecommit.

### Compile-level re-probe (#9927)

Probe D is probe C of Member features (#9825): the same command, arm B, at the
base commit, with C's `--features` list minus the `reify-ast/serde` and
`reify-ir/serde` entries that #9825 deleted:

    --features reify-compiler/test-support,reify-stdlib/test-support,reify-kernel-gmsh/stub_register,reify-kernel-occt/mesh-morph,reify-kernel-occt/test-fixtures,reify-kernel-openvdb/stub_register,reify-solver-elastic/linear-solve-fault-injection

Each run was a first build from the `target/` that lane `_lane-27` was seeded
with, base `target.gen.642` (basecommit `2eebd70872`). D2 ran after the
snapshot of that `target/` was restored, and its listing matched the seed's.
Both ran under the verify env, following Probe procedure. The generated
sources came from `scripts/tree-sitter-generate.sh` at the basecommit,
back-dated, and all six seeded `tree_sitter_inputs.stamp` files matched
`tree-sitter-freshness.sh --print-fingerprint`. Each capture also carries
`CARGO_LOG=cargo::core::compiler::fingerprint=info`, which logs every
non-Fresh unit with its mode, target and reason.

| Probe | HEAD | Base | Units (external + workspace) | Wall | Load avg (start → end) |
|---|---|---|---|---|---|
| D1: generated sources present, `--features`, directory mtimes left by the checkout (2026-11-15) | `2eebd70872` | gen.642 | **0** + 6 | 8:11.57 | 54.48/88.59/96.33 → 64.11/65.92/81.92 |
| D2: generated sources present, `--features`, directory mtimes restored before the arm B copy (2026-11-15) | `2eebd70872` | gen.642 | **0** + 3 | 7:36.63 | 69.32/86.10/82.73 → 66.77/66.43/73.79 |

D2 is the measurement. D1 ran first and is explained below. The walls are
indicative only: the load differs, and D2 ran after D1 on the same sccache.

D2 compiled reify-git-env, reify-test-support and reify-eval, nothing else.
Its fingerprint log names 239 non-Fresh units: the reify-git-env and
reify-test-support libs, reify-eval's lib unit test and its 236 `tests/*.rs`
targets. All 239 are `failed to read .../.fingerprint/...`, a hash the base
never had, and none is dirty. reify-eval prints its `Compiling` line for the
test-mode units; its lib Build unit and its build script are Fresh.

The log lists only non-Fresh units, so a unit it does not name was Fresh. D2
names none of the 25 units that `-p reify-eval` builds for these packages:

- reify-kernel-gmsh, reify-kernel-occt, reify-kernel-openvdb,
  reify-solver-elastic, reify-config and reify-mesh-morph: the lib, the
  build-script compile and the build-script run of each, 18 units. The first
  four are the build scripts that probe C compiled as new variants;
- reify-compute-contract, reify-compiler, reify-runtime and reify-doc-build:
  a lib each, 4 units;
- reify-eval's lib Build unit and its build script's compile and run: 3 units.

C − D2, as a set difference of package names, is the first two groups' ten:
reify-compiler, reify-compute-contract, reify-config, reify-doc-build,
reify-kernel-gmsh, reify-kernel-occt, reify-kernel-openvdb, reify-mesh-morph,
reify-runtime and reify-solver-elastic. C rebuilt them and D2 did not. They
are the units the host-profile cause rebuilt in C, through the four build
scripts and the normal edges that reach them. C and D2 also differ in base gen
and commit. Three manifest-touching commits landed between them: the stanza,
#9825's serde deletion (C emulated it with `--features
reify-ast/serde,reify-ir/serde`) and a comment-only edit of
reify-shell-extract's manifest. No build script changed. D1 splits the ten:
C − D1 is seven of them, and D1 − D2 is reify-kernel-occt, reify-mesh-morph
and reify-runtime, which D1 rebuilt through directory mtimes alone (below).
Hypothesis: C's checkout left directory mtimes in place as D1's did, so those
three had both causes in C, and C cannot say which one rebuilt them. The
profile cause suffices for each of them by manifest edges alone:
reify-kernel-occt and reify-mesh-morph have build scripts, and reify-runtime
depends on reify-config's.

What D2 did compile is the accepted splits and what reaches them:

- reify-git-env is the `test-utils` split (Member features):
  `reify-git-env/test-utils` cannot be named in `--features`, because
  reify-git-env is not a direct dependency of reify-eval, so its features are
  `[]` under `-p` and `[test-utils]` under `--workspace`.
- reify-test-support's only dependency that differs from `--workspace` is that
  reify-git-env lib.
- reify-eval's test-mode units dev-depend on reify-test-support, and the
  seed's `env!()` relink touches 125 sources under reify-eval's `tests/`. All
  237 logged `failed to read`, which does not apportion the two causes.

This agrees with a build-free comparison at `2eebd70872`. It takes recursive
unit identity (package, target, mode, features, platform, profile and the
dependencies' identities) over the `--unit-graph` of `-p reify-eval
--features <list>` and of `--workspace`. Of the 590 `-p` units, 240 have an
identity `--workspace` lacks: the reify-git-env and reify-test-support libs,
reify-eval's lib unit test and lib doctest, and its 236 `tests/*.rs` targets.
D2's 239 non-Fresh units are those 240 minus the doctest, which `--no-run`
never builds, and none lies outside the set. The comparison sees the hash
cause only. A file or directory mtime is not in the graph, which is why D1's
extra five lay outside it.

D1 compiled six packages: D2's three, and reify-mesh-morph, reify-runtime and
reify-kernel-occt. Its log has five non-Fresh units outside the identity set:

- reify-eval, build-script run: dirty, `StaleItem(ChangedFile)`, whose stale
  path is the directory `crates/reify-eval/../reify-kernel-gmsh/src`, with
  `stale_mtime` 2026-11-15 05:08:43 against the output's 2026-11-09 06:15:33;
- reify-eval, lib Build: dirty, `StaleDepFingerprint` on that build-script run;
- reify-mesh-morph and reify-runtime, lib Build: dirty, `StaleDepFingerprint`
  on reify-eval's lib, which they depend on (reify-eval dev-depends on both);
- reify-kernel-occt, lib Build: dirty, `StaleDepFingerprint` on
  reify-mesh-morph's lib, which its `mesh-morph` feature depends on.

The `UnitIndex(n)` in each reason resolves, in the unit graph of the same
selection, to the dependency named. The stale mtime is the moment of the
checkout. Probe procedure's base-commit block restored the mtimes of the
delta's files, but git also bumps the mtime of every directory that holds a
file it rewrites, 27 below the root here, and `crates/reify-kernel-gmsh/src`
held `kernel_real.rs`. The seed's bulk stamp covers directories too (its
`find` has no `-type f`), so a seeded lane has them at 2020-01-01, and
reify-eval's `build.rs` emits `rerun-if-changed` for every directory of its
hashed contributor crates. D2 differs from D1 in one step: after `target/` was
restored from the snapshot, every directory outside `target/`, `.git` and
`.task` was stamped back to 2020-01-01, and none was newer afterwards. The
base-commit block now does this.

D2's arm B copy came after that stamp, and no directory check followed it. The
copy's root was not back-dated, and `cp -a <root>/. tree-sitter-reify/src/` puts
the root's mtime on the destination, so `tree-sitter-reify/src` was newer than
2020-01-02 in D2, as in D1. That is derived from the procedure and reproduced
with the real generator in a scratch repo; the lane was not inspected after the
copy. Nothing in D2's graph watches the directory: tree-sitter-reify's
`build.rs` emits `rerun-if-changed` for files, and reify-eval's, the one
workspace build script in the graph that emits it for directories, does not hash
tree-sitter-reify (`NotHashed` in `WORKSPACE_CRATE_COVERAGE`), so D2's result
stands. Probe procedure now back-dates the root and ends every pre-probe
sequence with the directory check.

D2 ran with the splits closed by `--features`, so it says nothing about a
plain `-p reify-eval`. The fix pays off where features already match: the
kernels' accepted member-feature splits (Member features) still make a plain
`-p reify-eval` build those packages as feature variants.

## Limits

- **Workspace-member features.** Test-only and semantic member features
  still differ between `-p` and `--workspace`, so a lane still rebuilds the
  members that carry them and their dependents. They are accepted, and `check`
  reports each as an advisory MEMBER-SPLIT line. Measurements and decision:
  Member features (#9825).
- **Tree-sitter regeneration.** Removed by #9896 (option (e), esc-9896-3,
  ruled by Leo 2026-11-14). Before it, the generated sources were gitignored,
  so the acquire deleted them, and `build.rs` watched them, so a fresh lane's
  first build reran the build script. Measured on `-p reify-eval` (Tree-sitter
  share), with the other contributors present: the first build gained one unit,
  tree-sitter-reify, a 4.34 s build-script run in the clippy pair's
  `--timings`; the next invocation of the same test command compiled 8
  workspace units again, in 1:30.44 against 4.75 s with the sources present.
  Now `build.rs` runs `tree-sitter generate grammar.js --abi 14 -o
  $OUT_DIR/src`, copies `src/scanner.c` beside the outputs and compiles from
  there. It watches only `grammar.js`, `src/scanner.c`, `build_support.rs` and
  the resolved CLI, and regenerates when a generation key (sha256 of
  `grammar.js` plus the CLI's `--version`) or the outputs manifest in
  `OUT_DIR` disagrees. Nothing it writes is watched, and nothing in
  `tree-sitter-reify/src` is read. Elsewhere, `scripts/tree-sitter-freshness.sh`
  now fingerprints only `grammar.js` and `src/scanner.c`, and
  `scripts/verify.sh` changed only in its comments: its
  `tree-sitter-generate.sh` leaf stays for the `tree-sitter parse` consumers of
  `src/`. Measured in the #9896 task lane on 2026-11-15: one
  `cargo test -p reify-eval --no-run` (22 units, 9:05) and then
  `git clean -Xfd -- tree-sitter-reify/src`, which left only `lib.rs` and
  `scanner.c`. Two further identical runs compiled 0 units (1.44 s and 0.78 s)
  and restored no file under `src/`. After `scripts/tree-sitter-generate.sh`
  rewrote `src/`, a fourth also compiled 0 units (2.19 s). Re-probed by #10046
  in a lane freshly seeded from gen.643, the first base gen built after #9896,
  and again after a replay of `_merge-verify`'s reset in that lane: in both
  pairs the second identical run compiled 0 units, and tree-sitter-reify's
  build-script run stayed Fresh in each first run. A mid-verify trigger,
  closed by #10144 for these two cases: they touched `grammar.js` and
  cargo-checked into the lane's `target/`, which in a task lane re-ran the
  build script (measured). That they made the `_merge-verify` bumps, and so
  left other run dirs older than `grammar.js` for the next verify to rebuild,
  is a hypothesis. They now build a fixture crate in a private target dir, and
  the suite's runner fails a case that moves a build input's mtime. That stops
  these cases' bumps and does not reset `_merge-verify`'s current `grammar.js`
  mtime, so its older run dirs are expected to re-run once; the next
  `_merge-verify` verify will show whether bumps there end. The other trigger,
  the freshness force after a seed, is closed by #10168, which evicts the
  dormant stale run dirs at promote (PRD warm-lane-pool-cow-seeding.md §9.5
  inv.16).
  Details: Tree-sitter re-probe after #9896 (#10046).
- **Feature selections.** A non-default selection such as
  `-p reify-gui --features gui` is a resolution of its own, and the gate does
  not cover it.
- **What the gate proves.** The gate checks `cargo tree` resolution and
  `cargo test --unit-graph` profiles, not compiled units: profiles are
  compared per unit key, not along dependency edges (Host profiles), and
  nothing is built. Resolution reproduced the task's observed syn
  fingerprint exactly, and the probes above are the compile-level evidence
  for features. Probe D2 (Host profiles), a compile-level re-probe by #9927
  on a base gen built with the stanza, is the compile-level evidence for host
  profiles, on `-p reify-eval` alone.
- **Cold and release builds.** Every Measurements row outside the Cold build
  subsection is a warm-lane build, whose base has already compiled the
  `--workspace` external variants the union pins. A cold target must compile the
  union's whole dependency set: tokio, the url/icu stack, nalgebra, regex,
  futures and serde_json. Every covered member depends on the union, including
  the DAG root reify-core and, by their manifests, the otherwise dependency-free
  reify-gcode and reify-spec-conformance, so none of them can start before the
  union's metadata exists. The Cold build subsection of Measurements gives the
  cost for reify-core.

  Dev-only features come along. The union pins tokio with `test-util`, so
  every build of a covered member, production `-p` and release builds
  included, compiles it in. This is deliberate; the reason is the
  **Normal, not dev, pins** bullet in Mechanism.
- **A lower bound only.** `--workspace` includes the union's own pins, so the
  gate cannot see over-pinning. Two pins pass it:
  - a pinned feature no member needs any more;
  - a pinned package no member reaches any more, for example after a
    dependency is removed.

  Either one is still compiled into every member, release builds included.
  Only `generate` sheds them, because it starts from an empty region. After
  removing a dependency or a feature, run `generate` and review the diff of
  the union manifest.
- **HOST-UNION over-approximates.** Optional and platform-specific path
  dependencies count even when inactive, so the rule fails loud, never silent.
- **Side attribution (#9873).** `cargo tree`'s text has no host/target
  marker. `--workspace` prints a member reached on the host side as two depth-0
  roots, which can be textually identical, and its `(*)` dedupe spans roots.
  `--workspace` also lists every member's `[dev-dependencies]` wherever the
  member appears, including below another member's build edge to it, while `-p`
  lists only the selected member's: the `-p` trees of reify-eval, reify-audit,
  reify-config and reify-syntax hold 0 nested dev sections, against 27 in
  `--workspace`.

  Decision. `--no-dedupe` is infeasible: on the real workspace it was stopped
  after 600 s at 4.28 GB / 36.2M lines, against 1,660 lines in 0.68 s deduped.
  So `check` walks the deduped graph, where a `(*)` line resolves to the first
  line of the same (node, side). It takes the closure from every member root,
  that is every root but the host copy of a member printed twice, so each target
  root and a proc-macro's one root, which is on the host side. It follows
  dev-dependencies only at those roots. It places a member's two roots by
  cargo's printing rules: a node's first line lists its dependencies and every
  later line is `(*)`, which a node without dependencies never gets, and there
  is one feature set per package and side. Each pair that no line printed so far
  decides doubles the side assignments still open, so `check` exits 2, naming
  the undecided pairs, once more than 64 are open; the real workspace has one
  pair.

  Effect on the real workspace. One member, reify-build-utils, is printed as
  two roots, and exactly one side assignment survives. The `--workspace`
  external set drops the 5 phantom HOST variants that reify-build-utils'
  dev-dependencies, listed below its build edges, used to put there (tempfile
  3.27.0, rustix 1.1.4, getrandom 0.4.2, linux-raw-sys 0.12.1, once_cell 1.21.4;
  450 → 445 variants), and adds none. The SPLIT verdict, the 37 `-p` sets and
  the 146 MEMBER-SPLIT (variant, selection) pairs are unchanged. `generate` on
  the real workspace leaves the union manifest and `Cargo.lock` byte-identical,
  so neither the union nor `crates/reify-eval/engine_hash_closure.txt` needs
  regenerating.

  Scratch reproductions, fixed and pinned by the gate's fixtures. These are
  real cargo 1.96 workspaces of path members plus offline-cached memchr 2.8.1 /
  log 0.4.30. A host-side member whose host root is printed before the build
  edge to it used to give a spurious `SPLIT ... no host variant`, and in the same
  shape it masked a real target split, even one whose differing dependency is a
  leaf. Fixtures:
  `check_and_generate_are_green_when_a_host_side_members_host_root_is_printed_before_its_build_edge`,
  `check_reds_and_generate_pins_a_target_split_that_a_host_root_used_to_mask` and
  `check_reds_on_a_leaf_target_split_that_a_host_root_used_to_mask`. A fourth,
  `check_finds_a_host_variant_whose_only_expanded_line_sits_below_a_dev_section`,
  pins that a subtree whose only expanded copy sits inside another member's dev
  section is still read. Skipping such sections, the refuted fix, lost real
  variants: on the real tree reify-build-utils and its HOST toml 0.8.2 are
  expanded only below reify-audit -> reify-syntax's `[dev-dependencies]`.

  Refuted risk. A phantom variant can neither mask a host split nor be pinned.
  One feature set per side makes a phantom line the same node as any real line
  of its key, and `-p` trees list no nested dev sections, so no `-p` set holds
  a phantom.

  Remaining limit. `check` exits 2, naming the member, when two side
  assignments obey the rules and resolve different packages
  (`check_exits_2_when_the_tree_cannot_say_which_root_of_a_member_is_its_host_copy`).
  The shape: both of a member's roots are first expanded at the roots, its own
  features are identical on both sides, and a dependency is reached only through
  those two roots, with side-dependent features. No such shape exists on the
  real workspace today.

  Context: the `--no-dedupe`, nested-dev-section and scratch-workspace numbers
  were measured in #9873's architect session (HEAD a9a17b3254, cargo 1.96.0);
  the real-workspace effect was re-measured at implementation on the same base
  and cargo, 2026-11-07.
