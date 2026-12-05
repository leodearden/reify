# Getting Started with Reify

This walks through editing your first `.ri` file, re-running it, and opening the GUI. Assumes you've already finished the `Install` section in the top-level [README](../README.md) (the `.deb` or AppImage from the release page). AppImage users: use `./Reify_*_amd64.AppImage cli` wherever this guide says `reify`, except `reify gui`. To open a file in the GUI, pass it to the AppImage itself (`./Reify_*_amd64.AppImage m5_geometry.ri`). Contributors building from source, from the checkout root: use `./target/release/reify` and `examples/m5_geometry.ri` wherever this guide says `reify` and `m5_geometry.ri`, and skip the curl.

The examples live in the repository, not in the package. Fetch the one this guide uses into your current directory:

```sh
curl -fsSLO https://raw.githubusercontent.com/purposeshape/purposeshape/main/examples/m5_geometry.ri
```

`main` moves on after each release. If `reify check` rejects the file, or its output differs from section 1 below, put your release's tag (for example `v0.2-alpha`) in the URL in place of `main`.

## 1. Sanity check

```sh
reify check m5_geometry.ri
```

You should see:

```
  OK Flange#constraint[0]
  OK Flange#constraint[1]
All constraints satisfied.
```

`reify check` also builds the design's geometry, so it reports the geometry and kernel errors that `reify build` would. It also runs the design's compute targets, such as FEA solves, as `eval` and `build` do, so a check can take as long as a build. Like `eval` and `build`, it exits 1 whenever it prints an `error:` line, even if its last line says "All constraints satisfied." That line speaks for the constraints only.

## 2. Build a STEP file

```sh
reify build m5_geometry.ri -o /tmp/flange.step
```

Open `/tmp/flange.step` in any STEP viewer (FreeCAD, KiCad's 3D viewer, Online ones). It's a simple cylindrical flange — 50 mm radius, 10 mm tall.

## 3. Edit a parameter

`m5_geometry.ri` looks like:

```
module m5_geometry

structure def Flange {
    param radius : Length = 50mm
    param height : Length = 10mm
    param hole_count : Int = 6
    param bolt_circle_radius : Length = 35mm
    param hole_radius : Length = 3mm

    constraint radius > bolt_circle_radius
    constraint hole_count > 0

    let body = cylinder(radius, height)
}
```

Try changing `radius : Length = 50mm` to `200mm`. Re-run `reify build` and open the new STEP — bigger flange. Try setting `radius` smaller than `bolt_circle_radius` — `reify check` will tell you which constraint failed.

The `mm` suffix is meaningful: the unit is part of the type. Try `radius : Length = 50` (no unit) — `reify check` rejects the file before checking anything, and exits 1:

```
error: parameter 'radius' declared `Scalar[m]` but its initializer evaluates to `Int`; declared type and initializer dimension must agree
```

### An unfinished input leaves a constraint indeterminate

Delete the default instead (`param radius : Length`). `radius` now has no value, so the constraint that reads it cannot be decided either way:

```
  INDETERMINATE Flange#constraint[0]: undefined inputs: Flange.radius
  OK Flange#constraint[1]
warning: constraint Flange#constraint[0] indeterminate: undefined inputs: Flange.radius
error: failed to compile geometry operation: argument 'radius' for cylinder is unresolved (Undef)
error: all geometry operations failed; no geometry output produced
No constraints violated (1 indeterminate).
```

The constraint is INDETERMINATE, not violated: an unbound parameter is an *expected* cause of indeterminacy, because the design is deliberately unfinished (INV-SF-4 in [design-invariants](legibility/design-invariants.md)). The cylinder that reads `radius` cannot be built without it, though, and those geometry `error:` lines make plain `reify check` exit 1, like `eval` and `build`.

`--strict` is a separate gate, and it covers INDETERMINATE constraints only. Delete the default of a parameter that no geometry reads (`param hole_count : Int`) and plain `reify check` reports the indeterminate constraint, with no error, and exits 0:

```
  OK Flange#constraint[0]
  INDETERMINATE Flange#constraint[1]: undefined inputs: Flange.hole_count
warning: constraint Flange#constraint[1] indeterminate: undefined inputs: Flange.hole_count
No constraints violated (1 indeterminate).
```

`reify check --strict` prints the same lines, then fails, exit 1, in place of the last one:

```
Strict check failed: 1 constraint(s) INDETERMINATE:
  Flange#constraint[1]: undefined inputs: Flange.hole_count
```

### Let the solver choose a value

Write `param radius : Length = auto` to let the solver pick `radius` from the constraints. With only `constraint radius > bolt_circle_radius`, `reify check` refuses, exit 1, and names the missing bound:

```
error: strict auto parameter resolution is not uniquely determined: no constraint bounds `Flange.radius` above. Only the constraints declared in `Flange` take part in its solve, and they bound it only below, so a solve could only return the edge of the solver's internal default domain — add the missing bound in `Flange`, give `Flange` an objective, or declare it `auto(free)`
```

Of its remedies, add the missing bound: an objective does not stand in for it today (`minimize radius` still fails, and `maximize radius` returns `Flange.radius = 10 m`, the edge of that default domain).

Add an upper bound, `constraint radius < 80mm`, and it resolves. `reify check` prints three `OK` lines and `All constraints satisfied.`, and `reify eval` prints `Flange.radius = 0.0575 m`. With no objective, the solver picks the centre of the (35mm, 80mm) bracket. An objective whose optimum lies inside the bracket picks that optimum: add `minimize (radius - 40mm) * (radius - 40mm)` and `radius` resolves to 40mm (`reify eval` may show solver rounding in the trailing digits). A plain `minimize radius` or `maximize radius` does not move the value to a bound today: `minimize radius` still gives the centre, and `maximize radius` makes `reify check` exit 1 with `error: strict auto parameter resolution is not uniquely determined`.

Every CLI command that evaluates a design, `check` (including `--strict`), `test`, `build`, `eval` / `run`, `report` and `explain`, resolves `auto`, and so does the GUI viewport. Whether the editor and the GUI's definition-preview pane do yet, every place `auto` may appear, what objectives do today, and what to do when it does not resolve: the `solving` chunk of the language reference ([`crates/reify-mcp/src/tools/chunks/solving.md`](../crates/reify-mcp/src/tools/chunks/solving.md)) and [spec §9.3](reify-language-spec.md#93-auto-resolution).

## 4. Open the GUI

Launch **Reify** from your desktop's application menu, or run `reify-gui` in a terminal (AppImage: run the downloaded file). With no file argument it opens on the **Start view**, which has three parts:

- **Mode** — Design, Assistant or Debug. Design is the plain editor and viewer. Assistant shows the assistant panel and needs Node.js on your `PATH` (the version is in the README's [System requirements](../README.md#system-requirements)) as well as a Claude Code login on the machine. Debug opens a local control port that tools on this machine can drive (default `127.0.0.1:3939`; set `REIFY_DEBUG_PORT` to change it).
- **Document** — **Open…** picks an existing `.ri` file; **New…** asks for a path and writes a minimal module template there, then opens it. You can also type a path and press Open or Create. A file that cannot be opened or created shows an error on the Start view instead of leaving it.
- **Recent** — files you opened before; click one to reopen it.

Choose **Open…** and pick `m5_geometry.ri`. The GUI shows a 3D viewer, an outline of the design, parameter sliders, and a constraints panel. Edit a parameter — the geometry updates live.

To see the model's edges, press the **Edges** button in the toolbar or the `E` key: every edge is drawn in black over the shaded mesh, whatever is selected. Press it again to turn it off. The setting is off by default.

You can also skip the Start view by passing the file: `reify-gui m5_geometry.ri` (or, with the `.deb`, `reify gui m5_geometry.ri`). With the AppImage, pass it to the downloaded file: `./Reify_*_amd64.AppImage m5_geometry.ri`.

### For contributors: running the GUI from a checkout

```sh
scripts/run-gui.sh examples/m5_geometry.ri
```

builds and launches the release-mode GUI. If you want hot-reload of frontend changes (e.g. you're poking at the SolidJS code), use `scripts/run-gui-dev.sh` instead. It also opens an MCP debug listener on `127.0.0.1:${REIFY_DEBUG_PORT:-3939}` for instrumented automation. Set `REIFY_DEBUG_PORT` to a different port to avoid collisions when running concurrent worktrees.

## 5. Try other examples

The 50+ files under [`examples/`](https://github.com/purposeshape/purposeshape/tree/main/examples) in the repository exercise different language features:

| File | What it shows |
|------|---------------|
| `m5_geometry.ri` | Simplest cylinder; the smoke-test baseline |
| `continuous_cost_min.ri` | Letting the solver size a dimension (`auto`) under a cost objective |
| `bracket.ri` | A more elaborate parametric part |
| `m8_units.ri` | Dimensional analysis examples |
| `m8_tolerancing.ri` | Tolerance propagation |
| `m9_constraint_def.ri` | Defining custom constraints |
| `m11_field_calculus.ri` | Field operations (gradient, divergence) |
| `large_assembly.ri` | Multi-part assembly |
| `kinematic/` | Kinematic linkages (closed chains, joints) |
| `topology_selectors/` | Persistent face/edge naming |
| `multi_load_bracket.ri` | Multi-load-case FEA: 3 load cases, stress envelope, LRFD superposition |

If one fails to parse or check, that's a real bug — please report it (see [README "Feedback"](../README.md#feedback)).

## 6. Next reading

- [Language spec](reify-language-spec.md) — full grammar and semantics
- [Stdlib reference](reify-stdlib-reference.md) — built-in geometry, types, traits
- [Implementation architecture](reify-implementation-architecture.md) — how the engine fits together
- [Multi-load-case FEA](stdlib/multi-load-fea.md) — multi-case solver, stress envelopes, `linear_combine` superposition

## Common issues

**(Source builds) `cargo build` fails on `reify-kernel-occt`** — OCCT 7.8 is missing or wrong version. Re-run `scripts/setup-dev.sh`; it adds the FreeCAD PPA and pins to 7.8.

**GUI fails to launch with a webkit/gtk linker error** — from a source build, Tauri 2 webview deps are missing: re-run `scripts/setup-dev.sh`. From the AppImage, install GTK 3 and the GL libraries (`sudo apt install libgtk-3-0t64 libopengl0 libegl1 libgles2 libgl1`) or use the `.deb`.

**The AppImage won't start (FUSE error)** — install `libfuse2t64`, or run it with `APPIMAGE_EXTRACT_AND_RUN=1 ./Reify_*_amd64.AppImage`.

**(Source builds) `reify build` hangs for minutes** — first run on a fresh checkout includes a tree-sitter generate (60s) and OCCT C++ compile (a few minutes). Subsequent runs are fast.

**`reify check` reports "Parse error"** — the `.ri` file uses a feature that's not yet stable. Try `m5_geometry.ri` to confirm your install is healthy, then file an issue with the failing file.

**`reify check` exits nonzero but I didn't write a `constraint`** (or: check said fine, but my part is wrong) — `check` fails on any Error-severity diagnostic: compile, eval, geometry/kernel or constraint. That is INV-SF-2 in [design-invariants](legibility/design-invariants.md), and `eval` and `build` follow the same rule. So a module with no constraints still exits 1 when its geometry fails, and it can still end with "All constraints satisfied.", which is about constraints only. Read the `error:` lines and the exit status, not that last line. `--strict` is separate and unchanged: it additionally fails on INDETERMINATE constraints and has no bearing on errors (see "An unfinished input leaves a constraint indeterminate" in section 3).
