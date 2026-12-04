# Best-practices corpus — index

Small, single-idiom `.ri` exemplars. Each file demonstrates **one** language or
stdlib idiom that is easy to get wrong, together with the anti-pattern it
replaces. They are reference material for authoring designs, not designs
themselves — nothing here is meant to be a useful part.

**Everything in this directory is compile-gated.** `examples/` is walked
recursively by
`crates/reify-compiler/tests/harness_compilation_surface/examples_smoke.rs`, so
every file here must parse and compile with the stdlib prelude at zero Error
severity, and is additionally evaluated by the corpus-wide eval gates in
`crates/reify-eval/`.
A file that cannot reach a clean compile does **not** belong here — an exemplar
that does not work is worse than no exemplar. Do not add a `SKIP_SET` entry to
exempt one.

**It is constraint-gated too.** `crates/reify-eval/tests/harness_corpus_gates/best_practices_constraint_gate.rs`
(task #6215) walks every `.ri` file here: each constraint must be `Satisfied`,
or pinned `Indeterminate` with a documented reason — never `Violated`. See
that file's module doc for the full contract (bidirectional allowlist
checking; why this is not a `SKIP_SET`). E.g. `clearance_oracle.ri`'s two
geometry-consumer constraints are pinned Indeterminate on this gate's pure
value-eval surface by design — see its row below. That surface is kernel-less
(`Engine::new(.., None)`), so it is NOT the surface `reify check` runs: since
task 5748 the CLI realizes geometry and resolves those same two constraints.
The gate pinning them Indeterminate and the CLI reporting them OK are both
correct — read every Indeterminate here as "on a kernel-less engine".

## How to use this index

**Before probing the language, grep this file.** The corpus exists because
design sessions repeatedly burn verification runs on throwaway probe files
re-discovering the same semantics. If the idiom is listed below, read the
exemplar instead of probing.

**Before adding a file, add its row.** `examples_smoke.rs`'s
`best_practices_index_matches_corpus_directory` pins a bidirectional invariant —
every `.ri` here is named in this index, and every file named here exists — so a
file and its row land in one commit, never two. The full graduation procedure is
in `.claude/skills/reify-design/SKILL.md` under "Session wrap — graduate your
probes".

Verify both with:

```sh
cargo test -p reify-compiler --test harness_compilation_surface examples_smoke::
```

## Idioms

| Exemplar | Idiom | Anti-pattern it replaces |
|---|---|---|
| `negation.ri` | Unary minus is a first-class prefix operator on dimensioned and dimensionless values, and composes in operand position. | `0mm - x` / `x * -1` as a sign-flip workaround. |
| `hollow_primitives.ri` | `tube(outer_r, inner_r, height)` (base at z=0; needs `inner_r < outer_r`) and `cylinder_centered(radius, height)` for hollow and origin-centred solids. `box_centered` is an op-identical alias for `box`. | `difference(cylinder(R,h), cylinder(r,h))`; a manual `translate(..., -h/2)` to centre a cylinder. |
| `symmetry_mirror.ri` | `mirror` returns a reflected **copy** — `union(g, mirror(g, plane_yz(0mm)))`. Plane ctors take exactly one offset arg; the 3-arg form `mirror(g, point3(0mm, 0mm, 0mm), dir(1, 0, 0))` needs a dimensioned origin, and a bare one is rejected at build. | Authoring both halves of a symmetric part by hand. |
| `bolt_circle.ri` | 4-arg value form `circular_pattern(g, axis_z(point3(...)), n, 360deg)`; the angle is the **total sweep** (step = total/count), and `axis_*` takes exactly one `point3`. | Placing each hole by hand at a computed angle. |
| `clearance_oracle.ri` | `intersects(a,b)` / `distance(a,b)` on **let-bound** geometry answers collision and gap exactly, including **full containment** — a nested solid reads `intersects = true` / `distance = 0 m`, not a positive gap, so `not fouls` covers nesting. `reify check` realizes geometry and answers these too, so gate clearance under it; only a kernel-less surface — an OCCT-less build, or the in-process corpus gate — reports them INDETERMINATE. | Confirming clearances by eyeballing the viewport, or hand-computing a gap from params. |
| `discrete_choice.ri` | A binary +-1 choice kept in the model as a `Bool` auto read by a constraint: `param b : Bool = auto(free)`, `let s = if b then 1.0 else -1.0`, `constraint s * s == 1`. `auto` is legal only as a binding **value** — `auto s : Real` is a parse error. The file models the continuous `Real` form; its header explains both forms' caveats. | Hard-coding one alternative and hand-editing the file to try the other. |
| `angle_crossings.ri` | An angle reading of an **arc-measure** ratio is an explicit crossing: `* 1rad` to enter Angle, `/ 1rad` to leave — always the no-space literal (`1 rad` is a parse error). Arc length is `r * theta / 1rad`; `omega = 2*pi * f * 1rad` is the separate 2π rad/cycle class. A *trigonometric* ratio needs no crossing — `atan`/`atan2`/`asin`/`acos` and the geometry `angle` queries return Angle directly. | `let theta : Angle = s / r` and `let arc : Length = r * theta` — both hard errors; unannotated, `r * theta` silently yields `m·rad` instead of a Length. Also `* 1rad` on a trigonometric ratio: it compiles and gives a *different* angle. |
| `dimensioned_arguments.ri` | **Why a part comes out 1000x too big**, and **what units geometry arguments take**: every length-semantic argument carries one — `box(20mm, 20mm, 10mm)`, never `box(20, 20, 10)`. A bare number is **rejected**, not read as metres and not read as millimetres (bare `0` included). `20mm`, `2cm` and `0.02m` are one value, not three. A direction is a `dir(x, y, z)` with bare components, and a dimensioned component is **rejected**. The other dimensionless slots — `scale` factors, repeat counts — stay **bare** too, and that half is an authoring rule you uphold, not one the compiler enforces. Gate on `reify eval`: a green `reify check` is not the same answer. | `box(20, 20, 10)` written hoping bare numbers mean mm — a silent 1000x scale error, had it been accepted. |
| `dimensioned_construction.ri` | **Give a material its stiffness (Young's modulus) and density**, **set a speed or acceleration limit**, **write a param/let default**, and **why a plain number is not accepted there**: the value carries a unit of the slot's own dimension — `Material(name: "steel", density: 7850kg/m^3, youngs_modulus: 200GPa)`, `param t : Length = 5mm`, `param max_speed : Velocity = 300mm/s`. A bare number is dimensionless and **rejected**, not read as mm, GPa or SI. A compound quantity has two spellings: the literal `300mm/s` in a structure position, and `300.0 * 1mm / 1s` inside a `fn` body or `fn` parameter default, which has no unit registry — the same value with the same type. Units on geometry arguments: `dimensioned_arguments.ri`. | `Material(.., youngs_modulus: 200)` or `param t : Length = 1.0`, written hoping a bare number means mm or SI — a compile error. `300mm/s` inside a `fn` body — an error, since a `fn` has no unit registry. |
| `directions.ri` | A direction — a joint **axis**, a face **normal**, the way to **point a load** — is a `Direction`, written `dir(x, y, z)`: unit, dimensionless and signed by construction, or a datum projection (`axis.dir`, `plane.normal`). Geometric operations need no conversion: `-d`, `5mm * d`, `dot`, `cross`, `d.x`, and `dir(cross(a, b))` for a unit normal. `vector(d)` is the one explicit conversion back to `Vector3<Dimensionless>`, and there is no implicit coercion either way. | A `vec3(..)` at an axis, normal or direction slot — a check error hinting `write dir(x, y, z)` — and the retired bare-scalar axis triples. |
| `feature_datum_as_op_arg.ri` | **Pattern around a hole's axis** or **mirror about a face**: pass the feature's datum straight to the op — `circular_pattern(peg, hole.axis, n, 360deg)`, `mirror(g, side.plane)` with `side` a selected face. The datum's receiver is a let-bound geometry or a selection over one, even an inline `single(faces_by_normal(g, dir(1, 0, 0), 1deg)).plane`, and inline and let-bound build the same solid (spec §3.3.3). A box's `.plane` is an ambiguity error. A datum read inside a `constraint` is INDETERMINATE today (spec §3.3.3, tracker #10160), so let-bind it there. | Rebuilding the datum by hand (`axis_z(point3(...))` copying the hole's placement), a second copy that drifts when the part moves; let-binding every datum before the op. |
