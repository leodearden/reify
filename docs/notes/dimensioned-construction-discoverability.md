# Dimensioned-construction discoverability: acceptance walk

## Provenance

| Field | Value |
|---|---|
| PRD | `docs/prds/v0_6/dimensioned-construction-strictness.md`, leaf ζ₄ (docs-truth 4 of 4) |
| Task | #6915 |
| Branch | `task/6915`. BEFORE at `90ff274f39` (`Merge task/5767 into main`, the merge-base). FIRST PASS at `HEAD`, which was `5392f09032`, the commit "docs(reify-design skill): index dimensioned_construction.ri by intent" (plan step-3). SECOND PASS on an uncommitted working tree, between that commit and FINAL. FINAL at `628fbd5079`, the commit "docs(units, parameters, structures chunks): route the construction-boundary goals to dimensioned_construction.ri". Branch shas are pre-rebase; the subject identifies the commit after a rebase. |
| Date | First pass 2026-12-02 23:57 UTC; final walk 2026-12-03 00:02 UTC |
| Acceptance kind | `manual`: this committed transcript is the acceptance |
| Instrument | `git grep -n -i -E '<pattern>' <rev> -- $S` |
| `$S` | `crates/reify-mcp/src/tools/chunks examples/best_practices/INDEX.md .claude/skills/reify-design/SKILL.md` |

**Why grep is the instrument.** Reify has no intent-search engine. An author
reaches a rule through a topic chunk fetch (`reify_language_reference`), or by
grepping `examples/best_practices/INDEX.md`, which that file's "How to use this
index" section tells them to do before probing. So the walk greps those
surfaces for the words a goal phrase reduces to. Using `git grep <rev>` makes
every BEFORE run reproducible at its sha.

**The patterns were fixed before any result was read:**

| Query | Patterns |
|---|---|
| Q1 | `stiffness\|young'?s modulus` |
| Q2 | `speed limit\|acceleration limit\|maximum (speed\|acceleration)`, plus the token form `speed\|acceleration` |
| Q3 | `not accepted\|plain number\|bare number`, plus `param(eter)? default` |

**Verdict rule, applied per surface.** A query hits a surface only if one of
its hit lines (a) is prose or an INDEX/SKILL row, not a line inside a code
fence; (b) names the capability in intent terms; and (c) sits in a section or
row that names `dimensioned_construction.ri`.

The INDEX row and the SKILL bullet were written intent-first, so every query
hit them on the first pass. Judged at query level, the walk would therefore
have passed with the units chunk, the surface a chunk fetch returns, still
dead-ending. So each query is judged on every surface it is expected to reach.

## Verdict table

Evidence is given as heading or row anchors. Raw `file:line` appears only in
the stdout blocks below. The BEFORE and FINAL blocks are stamped with their
sha. The FIRST PASS blocks are stamped `HEAD:`; the provenance row names the
commit that was. The SECOND PASS block ran on an uncommitted working tree, so
no sha reproduces it.

| # | Goal phrase | Surfaces expected | Verdict | Evidence (anchor) |
|---|---|---|---|---|
| 1 | "give this material a stiffness" / "Young's modulus" | units chunk § *The Construction Boundary*; INDEX row; SKILL bullet | **HIT** (units chunk after fix) | units.md → § *The Construction Boundary*, opening sentence; INDEX.md → `dimensioned_construction.ri` row; SKILL.md → *Give a material its stiffness or density…* bullet |
| 2 | "set a speed limit" / "acceleration limit" | same three | **HIT** (units chunk after fix) | the same three anchors |
| 3 | "why is a plain number not accepted" / "units on a param default" | the same three, plus parameters.md and structures.md | **HIT** (units chunk, parameters.md and structures.md after fix) | the same three anchors; parameters.md → § *Setting Parameters*, the exemplar pointer; structures.md → § *Instantiation*, its rule paragraph and exemplar pointer |

## Per-query evidence

Each block is real stdout. Matched lines longer than about 120 characters are
cut and marked `…`.

### Q1: "give this material a stiffness"

```
$ git grep -n -i -E "stiffness|young'?s modulus" 90ff274f39 -- $S        # BEFORE
90ff274f39:crates/reify-mcp/src/tools/chunks/constraints.md:57:maximize subject.stiffness
```

Before this task Q1 dead-ends: the one hit is fenced code about an unrelated
objective.

```
$ git grep -n -i -E "stiffness|young'?s modulus" HEAD -- $S              # FIRST PASS
HEAD:.claude/skills/reify-design/SKILL.md:112:- **Give a material its stiffness or density, set a speed or acceleration limit …
HEAD:crates/reify-mcp/src/tools/chunks/constraints.md:57:maximize subject.stiffness
HEAD:examples/best_practices/INDEX.md:62:| `dimensioned_construction.ri` | **Give a material its stiffness (Young's modulus)  …
```

The INDEX row and the SKILL bullet hit. The units chunk **misses**: none of its
lines match.

```
$ git grep -n -i -E "stiffness|young'?s modulus" 628fbd5079 -- $S        # FINAL
628fbd5079:.claude/skills/reify-design/SKILL.md:112:- **Give a material its stiffness or density, set a speed or acceleration …
628fbd5079:crates/reify-mcp/src/tools/chunks/constraints.md:57:maximize subject.stiffness
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:57:Giving a material its stiffness (Young's modulus) or density, settin …
628fbd5079:examples/best_practices/INDEX.md:62:| `dimensioned_construction.ri` | **Give a material its stiffness (Young's mod …
```

### Q2: "set a speed limit"

```
$ git grep -n -i -E "speed limit|acceleration limit|maximum (speed|acceleration)" 90ff274f39 -- $S   # BEFORE
(no output, exit 1)
$ git grep -n -i -E "speed|acceleration" 90ff274f39 -- $S                                            # BEFORE
90ff274f39:crates/reify-mcp/src/tools/chunks/occurrences.md:18:    param travel_speed : Velocity
90ff274f39:crates/reify-mcp/src/tools/chunks/occurrences.md:20:    let heat_input : Energy / Length = (current * voltage …
90ff274f39:crates/reify-mcp/src/tools/chunks/occurrences.md:50:    param spindle_speed : AngularVelocity
90ff274f39:crates/reify-mcp/src/tools/chunks/stdlib.md:70:`pi`, `e`, `g` (gravity), `c` (light speed), `boltzmann`, `avo …
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:81:    param max_speed : Velocity = 300mm/s
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:93:    let steel = Steel(density: 7900kg/m^3, max_speed: 250mm/s)
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:106:    param max_speed : Velocity = 300mm/s
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:121:    sub base : Steel { max_speed = 300 }   // ArgTypeMismatch: …
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:140:fn rapid_speed() -> Velocity { 300.0 * 1mm / 1s }
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:145:    param travel : Velocity     = rapid_speed()
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:148:    param accel  : Acceleration = 2000mm/s^2
```

Before this task, every token hit is a code identifier inside a fence, or the
speed of light, so none meets (a).

```
$ git grep -n -i -E "speed limit|acceleration limit|maximum (speed|acceleration)" HEAD -- $S   # FIRST PASS
HEAD:.claude/skills/reify-design/SKILL.md:112:- **Give a material its stiffness or density, set a speed or acceleration limit …
HEAD:examples/best_practices/INDEX.md:62:| `dimensioned_construction.ri` | **Give a material its stiffness (Young's modulus)  …
```

The units chunk **misses**. Its token-form hits are the same fenced
identifiers as BEFORE.

```
$ git grep -n -i -E "speed limit|acceleration limit|maximum (speed|acceleration)" 628fbd5079 -- $S   # FINAL
628fbd5079:.claude/skills/reify-design/SKILL.md:112:- **Give a material its stiffness or density, set a speed or acceleration …
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:57:Giving a material its stiffness (Young's modulus) or density, settin …
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:58:acceleration limit, writing a `param` default: each fills a slot dec …
628fbd5079:examples/best_practices/INDEX.md:62:| `dimensioned_construction.ri` | **Give a material its stiffness (Young's mod …
```

Compared with BEFORE, the token form at FINAL gains exactly these four lines
and nothing else.

### Q3: "why is a plain number not accepted"

The Q3 blocks show only the lines from the expected surfaces. The other lines,
in geometry.md, stdlib.md and units.md § *Dimensioned Geometry Arguments*, are
the geometry-argument rule, which `dimensioned_arguments.ri` owns.

```
$ git grep -n -i -E "not accepted|plain number|bare number" 90ff274f39 -- $S   # BEFORE (expected-surface lines)
90ff274f39:crates/reify-mcp/src/tools/chunks/parameters.md:35:  A bare number is dimensionless, not millimetres by defau …
90ff274f39:crates/reify-mcp/src/tools/chunks/parameters.md:36:  parameter is dimensionless and takes a bare number.
90ff274f39:crates/reify-mcp/src/tools/chunks/parameters.md:42:    param ratio     : Real   = 0.5   // a Real is dimensio …
90ff274f39:crates/reify-mcp/src/tools/chunks/structures.md:60:rule, not a style: a bare number is an error (`ArgTypeMism …
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:61:- **a bare number** — it is dimensionless. It is not "mm by def …
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:99:A `Real` slot is dimensionless, so it takes a bare number, an ` …
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:115:    param width : Length = 50              // ParamDefaultType …
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:118:    let steel = Steel(density: 7850)       // ArgTypeMismatch: …
90ff274f39:examples/best_practices/INDEX.md:61:| `dimensioned_arguments.ri` | **Why a part comes out 1000x too big**, an …
$ git grep -n -i -E "param(eter)? default" 90ff274f39 -- $S                       # BEFORE
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:134:and a `fn` parameter default compile without one, whatever the …
90ff274f39:crates/reify-mcp/src/tools/chunks/units.md:165:  a compound literal is an error in a fn body and a fn paramet …
```

Before this task, the rule prose meets (a) and (b) but not (c): no section
names an exemplar.

At the FIRST PASS (`HEAD`), Q3 hit the new INDEX row and SKILL bullet. Its
chunk lines were BEFORE's, so the units chunk, parameters.md and structures.md
all **missed** on (c).

The SECOND PASS ran on an uncommitted working tree, so it is not reproducible
from a sha. That tree carried the units.md lead and an exemplar path on both
pointers. structures.md then hit, because its rule paragraph and
its pointer share § *Instantiation*. parameters.md still **missed**:

```
$ git grep -n -i -E "not accepted|plain number|bare number" -- $S             # SECOND PASS (working tree; parameters/structures lines)
crates/reify-mcp/src/tools/chunks/parameters.md:35:  A bare number is dimensionless, not millimetres by default, and bare `0` …
crates/reify-mcp/src/tools/chunks/parameters.md:36:  parameter is dimensionless and takes a bare number.
crates/reify-mcp/src/tools/chunks/parameters.md:42:    param ratio     : Real   = 0.5   // a Real is dimensionless, so a bare …
crates/reify-mcp/src/tools/chunks/structures.md:60:rule, not a style: a bare number is an error (`ArgTypeMismatch`), as it is …
```

Its prose hits sit under § *Rules*, and the exemplar pointer sits under
§ *Setting Parameters*.

```
$ git grep -n -i -E "not accepted|plain number|bare number" 628fbd5079 -- $S   # FINAL (expected-surface lines)
628fbd5079:.claude/skills/reify-design/SKILL.md:113:  `param` default — and why a plain number is not accepted there**:  …
628fbd5079:crates/reify-mcp/src/tools/chunks/parameters.md:35:  A bare number is dimensionless, not millimetres by defau …
628fbd5079:crates/reify-mcp/src/tools/chunks/parameters.md:36:  parameter is dimensionless and takes a bare number.
628fbd5079:crates/reify-mcp/src/tools/chunks/parameters.md:42:    param ratio     : Real   = 0.5   // a Real is dimensio …
628fbd5079:crates/reify-mcp/src/tools/chunks/parameters.md:74:Why a plain number is not accepted at a dimensioned slot,  …
628fbd5079:crates/reify-mcp/src/tools/chunks/structures.md:60:rule, not a style: a bare number is an error (`ArgTypeMism …
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:59:that is why a plain number is not accepted there.
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:66:- **a bare number** — it is dimensionless. It is not "mm by def …
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:104:A `Real` slot is dimensionless, so it takes a bare number, an  …
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:120:    param width : Length = 50              // ParamDefaultType …
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:123:    let steel = Steel(density: 7850)       // ArgTypeMismatch: …
628fbd5079:examples/best_practices/INDEX.md:61:| `dimensioned_arguments.ri` | **Why a part comes out 1000x too big**, an …
628fbd5079:examples/best_practices/INDEX.md:62:| `dimensioned_construction.ri` | **Give a material its stiffness (Young' …
$ git grep -n -i -E "param(eter)? default" 628fbd5079 -- $S                       # FINAL
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:139:and a `fn` parameter default compile without one, whatever the modu …
628fbd5079:crates/reify-mcp/src/tools/chunks/units.md:170:  a compound literal is an error in a fn body and a fn parameter de …
628fbd5079:examples/best_practices/INDEX.md:62:| `dimensioned_construction.ri` | **Give a material its stiffness (Young's mod …
```

## Wording changed because the walk failed it

1. **units.md, § *The Construction Boundary*.** The section now opens with one
   intent sentence: giving a material its stiffness (Young's modulus) or
   density, setting a speed limit or an acceleration limit, writing a `param`
   default, and why a plain number is not accepted there. It also gains the
   line "Worked, compile-gated exemplar:
   `examples/best_practices/dimensioned_construction.ri`." This fixed Q1, Q2
   and Q3 on the units chunk. Each goal phrase is kept on one source line so
   that a line-based grep can find it.
2. **structures.md, § *Instantiation*.** The "Every position the rule covers"
   pointer gains the exemplar path. This fixed Q3 there.
3. **parameters.md, § *Setting Parameters*.** The same pointer gains the
   exemplar path, and on the re-walk the goal words: "Why a plain number is not
   accepted at a dimensioned slot, worked and compile-gated: …". This fixed Q3
   there.

The INDEX row and the SKILL bullet needed no change: they were written
intent-first and hit from the first pass.
