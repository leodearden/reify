# compute-fea-hardening: canonical compute registration, LSP FEA posture, panic-safe compute boundary, NaN-safe ordering

**Status:** active. Authored 2026-07-06 from the bug-hotspot survey (`docs/notes/bug-hotspot-survey-2026-07-05.md` §H7 + latent bugs 8/9) and Leo's ratified hotspot-program decisions. Establishes **INV-FEA-1/2/3** (`docs/invariants.md`).

## Goal

A user running `reify build`/`reify test`/`reify eval` or driving the GUI never silently loses FEA-result registration and never crashes the process on malformed FEA input; an FEA-bearing `.ri` file open in the editor tells the user when a constraint's truth is undetermined instead of staying silent; and no sort/comparison in the numeric solve path treats `NaN` as `Ordering::Equal` without an explicit, reasoned policy.

Four independently-landable hardening slices, all long-standing repeated-omission classes surfaced by the survey:

1. **INV-FEA-1 (registration).** One canonical bundling point for compute-trampoline registration, replacing three independently hand-assembled, already-drifted bundlers (CLI, GUI, test_runner).
2. **INV-FEA-1 (LSP posture).** The LSP's trampoline-free posture becomes documented + locked (mirroring `cmd_check`'s existing posture *(2026-08-27: that `cmd_check` posture has since been overturned — see the dated CORRECTION box in Sketch §1; the LSP subtraction itself is retained)*) instead of silently dropping FEA-constraint truth; a hint diagnostic tells the user why.
3. **INV-FEA-2 (panic boundary).** The compute-dispatch boundary converts a trampoline panic into a structured `ComputeOutcome::Failed` instead of an uncaught process crash (CLI has **zero** `catch_unwind` today), then works down the ~30 panic-based Value-shape asserts that make the panic reachable in the first place.
4. **INV-FEA-3 (NaN ordering).** Every `partial_cmp(...).unwrap_or(Ordering::Equal)` site **on the FEA numeric solve path** gets an explicit, reasoned NaN policy (fail-closed guard or `total_cmp`), plus a grep gate so a new unguarded site can't reappear silently. Scoped deliberately: the covered scope, the deliberately-excluded set and the widening trigger are **Resolved design decision 9** — this is narrower than "all numeric crates", and the 2026-08-20 census found unguarded sites outside it that are owned by filed follow-up work, not by this gate.

## Background

- `docs/notes/bug-hotspot-survey-2026-07-05.md` §H7 (diagnosis + proposals) and latent bugs #8 (LSP drops FEA violations) / #9 (CLI panic-crash).
- `docs/invariants.md` INV-FEA-1/2/3 (this PRD is their named owner).
- Three confirmed repeated-omission incidents: esc-2962-66 (GUI), task 4458 (`cmd_build`), task 4468 (`run_tests`) — each fixed by an independent hand-rolled bundler; the GUI bundler has **already drifted again** relative to CLI (missing morph-producer registration), which is itself the strongest evidence that "fix the instance" without "fix the class" doesn't hold.
- Async-recalc Phase A (task **#5023**, deferred bookmark) is the long-term consumer of both the panic boundary (a background compute panic must resolve to `Failed` freshness, never an eternal spinner) and the LSP FEA answer (per-constraint computing/not-evaluated states supersede the hint diagnostic this PRD adds). This PRD wires a real dependency: **#5023 depends on** the panic-boundary task (D1) below.

**Anchors re-verified against `main` @ 2026-07-06** (survey anchors were dated 2026-07-05; `crates/reify-eval/src/compute_targets/elastic_static.rs` had 9 intervening commits — task #4870/#5008 body-arg work — that shifted line numbers materially; corrected anchors are used throughout this PRD, not the survey's).

## Sketch of approach

### 1. Canonical constructor (INV-FEA-1)

**Dependency-direction constraint (why this isn't a bare `Engine::new_production() -> Self`).** `reify-mesh-morph` normal-deps `reify-eval` (the `MorphProducer` seam lives in `reify-eval`); `reify-eval` can only take `reify-mesh-morph` back as a **dev-dependency** (`crates/reify-eval/Cargo.toml:166-175`, comment explicit about the cycle) — used today only by `test_runner.rs`'s own `#[cfg(test)]`-reachable code, but `build_test_engine` is *not* test-gated (it's called by production `run_tests`), so it **cannot** reference `reify_mesh_morph::register_morph_producer` at all without breaking any binary that links `reify-eval` as a library outside a `cargo test` build. CLI and GUI, by contrast, both normal/optional-dep `reify-mesh-morph` directly and already call `register_morph_producer` themselves. So the canonical bundler must live in `reify-eval`, own the two registrations `reify-eval` *can* make (`compute_targets::register_compute_fns`, `register_shell_extract_compute_fns`), and take the morph registration as an **opaque, caller-supplied fn pointer** — never a direct `reify_mesh_morph` reference — resolved into a **required enum arg** (see Contract §C1) so a caller cannot silently omit it the way GUI's bundler did.

Because GUI and CLI each build the underlying `Engine` differently (`Engine::new` vs `Engine::with_registered_kernel`) *before* wiring compute fns, the canonical mechanism is a **method on an already-constructed `&mut Engine`**, not a fresh top-level constructor — despite the survey's `Engine::new_production(...)` phrasing. See **Resolved design decisions** for the exact name.

Migrate the three hand-rolled bundlers (CLI `register_compute_trampolines`, GUI `EngineSession::from_engine`, test_runner `build_test_engine`) to delegate to it; add a grep-based architecture test that all three (and no fourth undelegated site) call it. GUI's migration fixes its missing morph-producer registration **as a side effect** — the actual esc-2962-66-class bug this PRD closes.

`cmd_check`'s deliberate trampoline-free opt-out (`crates/reify-cli/src/main.rs:450-471`, locked by `check_fea_violated_constraint_is_not_gated`, `crates/reify-cli/tests/harness_cli/cli_build_fea.rs:147`) needs **no change** *for this PRD's purposes*. It is the pattern the LSP posture work (§2) copies.

> **CORRECTION, 2026-08-26 — this opt-out has since been OVERTURNED.** Leo's ruling 2 in
> `docs/notes/driver-contract-matrix-draft.md` ("matrix CLOSED") makes `check` acquire the
> FEA compute trampolines and explicitly retires
> `check_fea_violated_constraint_is_not_gated`. The inversion is delivered by
> `docs/prds/v0_6/solver-driver-parity.md` leaf δ, whose §4.5 states that `cmd_check`'s
> posture rustdoc — which calls that test "an executable contract … changing it requires
> updating that test intentionally" — *is* the intentional update. The sentence above
> records this PRD's 2026-07-06 posture and is retained as the historical record; do not
> read it as a current statement of fact. **The LSP half of §2 is unaffected**: the LSP
> trampoline-free subtraction is explicitly retained by the same ruling and by
> `docs/prds/v0_6/driver-contract-implementation.md` §4.3. Correction owed and landed by
> that PRD's authoring session.

### 2. LSP posture (INV-FEA-1)

The LSP constructs 11 bare `reify_eval::Engine::new(...)` engines (`crates/reify-lsp/src/analysis.rs:99`, `diagnostics.rs:26/150/367/611/1154/1211/1229/1337/1443/1557/1631`), none registering compute fns — today **undocumented and untested**. `Satisfaction::Indeterminate` constraints are filtered out of the diagnostics list at exactly two sites (`crates/reify-lsp/src/diagnostics.rs:190,236`, both gated on `entry.satisfaction == Satisfaction::Violated`), so an FEA-dependent constraint produces **no diagnostic at all** — indistinguishable from "no constraint exists."

Two-part fix, Leo-ratified middle path (no keystroke-time solves under any guard scheme — rejected outright):
- **(a)** Document the posture (mirror `cmd_check`'s comment *(2026-08-27: `cmd_check`'s trampoline-free posture is retired — see the CORRECTION box in Sketch §1; the LSP posture stands on its own)*) + a locking test on a newly-authored FEA-bearing fixture (LSP tests use inline `&str` sources, not `.ri` files on disk — no existing FEA fixture in the LSP suite today).
- **(b)** Add a **hint diagnostic**: an FEA-dependent constraint that is `Indeterminate` under the trampoline-free posture gets a distinct, non-noisy `Severity::Info` diagnostic — "FEA constraint not evaluated in editor — run `reify test`" — once per document, per constraint. This is a **superseded-in-place** stopgap: async-recalc Phase A (#5023) is the long-term resolution (per-constraint computing/not-evaluated states); cited here as the consumer that will replace this hint.

### 3. Panic boundary (INV-FEA-2)

`invoke_compute_trampoline` (`crates/reify-eval/src/engine_compute.rs:102-119`) is the single generic dispatch point for **every** registered `ComputeFn` (elastic_static, buckling, modal, shell-extract — looked up by string `target` from a shared registry), so wrapping it here protects all of them, not just FEA. Today a panic inside any trampoline unwinds uncaught: GUI is saved incidentally by `engine_lock.rs`'s poison-safe wrapper; **CLI has none** — a reachable process crash on malformed/`Undef` FEA input.

Immediate fix (mandatory, ~10 lines): `catch_unwind` at `invoke_compute_trampoline`, converting a caught panic into `ComputeOutcome::Failed` + a regression test feeding `Value::Undef` at each positional arg of `solve_elastic_static_trampoline` in turn, asserting `Failed`, not a panic. Verified premise: today, `Value::Undef` at any of `material`/`length`/`width`/`height`/`loads` panics via the `other => panic!(...)` arms in `classify_material`, `extract_scalar_si`, and `extract_loads` respectively (the existing body-path and `AsPrintedZones`-Undef guards only intercept *those specific* shapes, not a bare `Undef` in the ordinary box-args path) — the RED test is real, not vacuous.

Per the placeholder-followups norm, the wrapper task is not "done" until its follow-ups are filed naming the sites — this PRD files them in the same batch (D2–D9 below): a **Result-based refactor** of the ~30 panic-based Value-shape asserts across `classify_material`, `classify_material_as_printed_zones`, `extract_material`, `extract_scalar_si`, `extract_loads`, `anisotropic_material_from_value`, `extract_point3_si`, `extract_vec3_si`, `extract_zone_process_params`, `scalar_si_field`, `real_field` (all in `crates/reify-eval/src/compute_targets/elastic_static.rs`, corrected span **3365–3873** — see Background), landing as one **early validate-all-inputs gate** at the top of `solve_elastic_static_trampoline`, generalizing the existing `AsPrintedZones`-Undef guard (corrected anchor **elastic_static.rs:457–470**, task #3787 precedent) so a malformed/`Undef` arg produces a diagnostic naming the offending arg instead of reaching the panic-based helpers at all.

### 4. NaN ordering (INV-FEA-3)

Fix the three sites the survey named plus two more the PRD's own repo-wide grep turned up in the survey's explicitly-named module list (`modal_ops.rs`, listed alongside solver-elastic/kernel-gmsh/fdm/shell-extract/mesh-morph/compute_targets):

| Site | File | What it orders | Policy chosen |
|---|---|---|---|
| Named (survey) | `crates/reify-kernel-gmsh/src/mesh_boundary.rs:519-539` (`find_closest_anchor`), unguarded `partial_cmp` at :537 | Anchor-matching by nearest distance | **Fail-closed** (finite-guard + `tracing::warn` + exclude non-finite candidates) |
| Named (survey) | `crates/reify-solver-elastic/src/adaptive.rs:266-292` (`mark_dorfler`), unguarded `partial_cmp` at :273-278 | Dörfler error-indicator marking | **Fail-closed** (finite-guard + `tracing::warn` once + treat non-finite indicators as zero-contribution/unmarked) |
| Named (survey) | `crates/reify-solver-elastic/src/interpolation.rs:337-...` (`TetSpatialIndex::build_recursive`), unguarded `partial_cmp` at :387-391 | kd-tree median split (BVH build) | **`f64::total_cmp`** |
| Found (grep sweep) | `crates/reify-eval/src/modal_ops.rs:441-446` | Ascending-frequency mode-order enforcement | **Fail-closed** (finite-guard + `tracing::warn` + skip the corrective resort, keeping the eigensolver's own ascending-\|λ\| order) |
| Found (grep sweep) | `crates/reify-eval/src/modal_ops.rs:2784-2801` (`nearest_node`) | Simply-supported-beam BC anchor placement | **Fail-closed w/ `total_cmp` fallback** (finite-guard + `tracing::warn`; function returns a bare `usize` so it cannot gracefully abstain — falls back to `total_cmp` for a deterministic pick rather than a hard panic) |

Per-site rationale is in **Resolved design decisions**. Repo-wide grep across the named crates found no further sites (checked `reify-fdm`, `reify-shell-extract`, `reify-mesh-morph` — zero matches; `reify-eval/{persistent_cache.rs, engine_build.rs, warm_pool.rs}` also have sites but are **out of the survey's named-crate list** — see Out of scope).

A grep-gate script (mirroring `scripts/check_event_inventory.sh`'s established pattern) wired into `scripts/verify.sh`'s lint step asserts no new unguarded `partial_cmp(...).unwrap_or(...Ordering::Equal...)` appears in the five named crates/modules going forward.

## Resolved design decisions

1. **Canonical bundler is a method, not a constructor.** `Engine::register_production_compute_fns(&mut self, morph: MorphRegistration)` in `crates/reify-eval/src/compute_targets/mod.rs` (beside `register_compute_fns`, line ~248) — **not** `Engine::new_production(...) -> Self`, because CLI/GUI build the underlying `Engine` via different constructors (`new` vs `with_registered_kernel`) before wiring compute fns; a fresh top-level constructor can't express that variance without duplicating each kernel-construction path. Named to read naturally at all three call sites: `engine.register_production_compute_fns(MorphRegistration::Enabled(reify_mesh_morph::register_morph_producer))`.

2. **`MorphRegistration` is a required enum arg, not an optional flag** (the omission-preventing mechanism):
   ```rust
   pub enum MorphRegistration {
       /// Caller normal/optional-deps reify-mesh-morph (CLI, GUI): supply the
       /// concrete fn pointer directly — reify-eval never names the type.
       Enabled(fn(&mut Engine)),
       /// Caller structurally cannot link reify-mesh-morph in production
       /// builds (reify-eval's own test_runner — dev-dep-only, see Sketch §1).
       /// `reason` is asserted non-empty by a unit test so this can't silently
       /// decay into an unexplained no-op.
       Unavailable { reason: &'static str },
   }
   ```
   No `Default`, no `Option<fn(&mut Engine)>` — a caller must name one variant explicitly. This is the direct fix for the GUI-drift class: an `Option`-shaped API lets a forgetful caller pass `None` and compile silently; the enum has no "forgot" state.

3. **Scoped down: no `#[must_use]`-wrapper / rename of `Engine::new`/`with_registered_kernel`.** The survey/brief floated renaming or `#[must_use]`-annotating the raw constructors so bypassing registration is visually distinct. Rejected as written: `Engine::new`/`with_registered_kernel` are long-standing public APIs with hundreds of call sites across the workspace's own tests; wrapping them in a must-use marker type is a blast-radius-disproportionate refactor for what the brief's own G2(c) signal already asks for structurally (**"the architecture test fails if a fourth engine-construction site bypasses [the bundler]"** — a grep-based test, not a type-level guarantee). Resolution: a prominent rustdoc comment on both raw constructors ("NO compute trampolines registered — call `register_production_compute_fns` unless deliberately building a trampoline-free engine; see `cmd_check`'s posture doc") **plus** the grep architecture test as the real enforcement mechanism (task A5). *(2026-08-27: the cited rustdoc target — `cmd_check`'s posture doc — is deleted by solver-driver-parity δ along with the posture itself; see the CORRECTION box in Sketch §1.)* Recorded here as a conservative in-session call, not re-litigated per-task.

4. **NaN-ordering fail-closed vs `total_cmp` policy** (the brief explicitly left this open, "choose per site"): fail-closed (finite-guard + `tracing::warn` + graceful degrade, mirroring the `through_thickness.rs:170-200` #3178 precedent) where the ordered quantity feeds a **correctness-relevant decision** the survey specifically flagged (anchor-matching mis-attribution; Dörfler-marking wrong elements; fundamental-mode identification — the frequency sort's own doc comment states its entire purpose is enforcing this contract). `total_cmp` where the sole purpose is a **deterministic tie-break for a spatial partition** whose result would already be geometrically meaningless on non-finite input for reasons upstream of the sort itself (the kd-tree median split — a NaN centroid already indicates upstream mesh corruption that manifests elsewhere in the solve; `total_cmp` keeps the recursive BVH build panic-free and deterministic without adding branch/log overhead to a hot recursive path). `nearest_node` is the one signature-constrained exception: it returns a bare `usize` and cannot abstain, so it gets both — a warn telemetry guard **and** a `total_cmp` fallback (never a hard panic; see next).

5. **No new dependency from `E5` (`nearest_node`) on `D1` (the panic boundary).** `nearest_node` is reached through the same generic `invoke_compute_trampoline` dispatch D1 wraps (modal analysis is a registered `ComputeFn` target too), so once D1 lands, a hard panic there would already resolve to `Failed` rather than a crash. But E5 and D1 are filed in the same batch with no ordering guarantee between them; rather than take a dependency edge purely to make "panic loudly" safe, E5 uses the graceful `total_cmp`-with-telemetry pattern unconditionally, so it's correct regardless of landing order.

6. **Grep-gates are standalone scripts, not new `reify-audit` `Pattern` variants.** Both A5 (compute-trampoline-registration drift) and F1 (NaN-ordering drift) are implemented as `scripts/check-*.sh` wired into `scripts/verify.sh`'s lint step + a `tests/infra/test_*_wired.sh` wiring test — mirroring the established `check_event_inventory.sh` precedent — rather than new `reify-audit` `Pattern` enum variants. `reify-audit`'s Pattern framework (CLI wiring, fixture corpus, `--pattern` flag plumbing) is heavier machinery than either check needs; `INV-FEA-3`'s registry entry itself says "lint+test," not "audit pattern." Recorded as a conservative choice — if a third such drift-guard is ever needed, revisit consolidating into `reify-audit` then.

7. **Result-refactor task granularity follows the real call graph, not one-task-per-function.** Grep-verified call graph (single call site per helper, confirmed against current `main`): `extract_scalar_si`/`scalar_si_field`/`real_field`/`extract_point3_si`/`extract_vec3_si` are call-graph leaves (no calls to sibling helpers); `extract_material`, `extract_zone_process_params`, `extract_loads` are also leaves; `anisotropic_material_from_value` calls `scalar_si_field`/`real_field`; `classify_material_as_printed_zones` calls `extract_point3_si`/`extract_zone_process_params`/`anisotropic_material_from_value`; `classify_material` calls `scalar_si_field`/`real_field`/`extract_material`/`classify_material_as_printed_zones`. Because Rust requires a caller to handle a newly-`Result`-typed callee in the **same commit** it changes (no partial-conversion compiles), and every one of these functions lives in the **same single file** (so the orchestrator's narrow-file-lock serializes them regardless of task count — splitting here buys review-size and rollback granularity, not parallelism), tasks are split by **call-graph layer** (8 tasks: D2–D9) rather than by individual function — grouping the five true leaf-primitives with near-identical single-match-arm bodies into one task (D2) to avoid five near-duplicate one-line-body tasks, while still cutting the ~500-line monolithic refactor the brief describes into 8 independently-reviewable, dependency-ordered pieces (down from a single task, up from the naive "5 tiny + 3 medium = 8" count only by the D2 grouping). This is the conservative reading of "split as much as reasonably possible": maximal splitting bounded by "each piece still has a coherent, reviewable, non-duplicate diff."

8. **D9 (the validate-all-inputs gate) slots in after the existing early guards, not before.** `solve_elastic_static_trampoline` already has a body-path pre-hydration guard (~429-455) and the `AsPrintedZones`-Undef guard (457-470) ahead of the `classify_material` call at line 478. D9 inserts its new gate **between line 470 and line 472** (immediately before "`// (1) Classify material`"), operating on the (possibly body-path-normalized) `value_inputs` — it must not disturb the two existing guards' behavior or ordering.

9. **INV-FEA-3's gate stays scoped to the FEA numeric solve path — KEEP-SCOPED** (task 5159; supersedes that task's own 2026-07-09 census). This was a *sequencing* call, not a rejection in principle: the widening was deliberately queued **behind** the hardening it would otherwise force, and the trigger for revisiting it is stated below.

   **AMENDED 2026-08-20 by task #6376 — the trigger HALF-fired.** `SCOPE_PATHSPECS` now covers `crates/reify-stdlib/*.rs`: that crate's four class-A sites were hardened and its three class-B sites annotated, so the "not honestly executable" objection below no longer holds for it. Everything else in this decision stands as written — `reify-constraints` remains class A and remains **excluded**, so KEEP-SCOPED is still the live policy for the rest of the out-of-scope set. The strikethrough-free way to read what follows: the census, the reasoning and the rule are the historical record of WHY the deferral was right; the per-class notes mark what task #6376 discharged. *(That "remains excluded" clause was true on 2026-08-20 and is superseded by the amendment immediately below.)*

   **AMENDED 2026-08-27 by task #6377 — the trigger is now FULLY FIRED.** `SCOPE_PATHSPECS` also covers `crates/reify-constraints/*.rs`. That crate's class-A hazard was closed at its root: `eval_objective_set` (`solver.rs`) now fails closed on a non-finite **accumulator** (`if !acc.is_finite() { return Err(ObjectiveAbstention::NonFinite) }`), which is resolution (i) of decision 4's taxonomy — the function already abstained on a non-numeric term and every caller already had a correct abstention path (drop the candidate / `FeasibilityOnly` / `UNDEF_OBJECTIVE_PENALTY`). The abstention became a structured `ObjectiveAbstention` in the amendment pass, replacing the bare `Option`, so the causes reach a user apart rather than as one disjunctive reason string; a later amendment split the non-finite case in two (`NonFiniteTerm` / `NonFiniteFold`), because a term whose own expression evaluates to `inf` is rejected *before* anything is folded and telling that user their "weighted fold" overflowed points them at weights that are not at fault. Because that one function is the choke point for **both gate-visible ordering sites** — `solve_ranked_impl`'s sort and `impl Ord for ScoredModel` — the single guard discharged both with no change to either sort (the crate's *other* objective fold, `registry.rs::eval_rank_cost`, feeds an ε-band anchor rather than any ordering site, so it is outside INV-FEA-3's scope and is untouched here), and the two `unwrap_or(Ordering::Equal)` sites now carry honest `// nan-safe:allow` escapes that may truthfully claim **finite** (the guard rejects ±Inf too), not merely "never NaN". Only `reify-eval`'s `engine_build.rs` remains class A, so KEEP-SCOPED is now the live policy for reify-eval and reify-ir alone. Compile-time `term.weight` validation — resolution (ii) — was deliberately NOT taken: it cannot close the finite-weight overflow path (see the corrected evidence bullet below) and would create the false impression that it had.

   **The behaviour change that "no caller signature changes" hides — recorded because it is one (added 2026-09-01, task #6377 amendment pass).** Resolution (i) leaves every caller's *type* alone but changes what **four** of them *return*, deliberately and fail-closed in each case. The mechanism — why the accumulator can go non-finite though every term value is finite, and why the only honest answers are "abstain" and "lie" — is stated once, at the guard in `eval_objective_set` (`solver.rs`), and is not restated here. **This record is the SINGLE inventory of who reclassified, to what, and which test holds it**; the guard comment deliberately carries no per-caller test-name list, so a rename rots one copy rather than two (amended 2026-09-16 after review found four such free-prose cross-references in production code with nothing enforcing them).

   **What the guard replaced was MEASURED, not assumed** (guard disabled, `non_finite_objective_fold_at_feasible_initial_returns_no_progress`'s fixture re-run): not a uniform prior `Solved`, but whichever garbage the poisoned cost surface produced — a `NaN` weight yielded a `NoProgress` carrying argmin's internal `Potential bug: "NelderMead: Reached unreachable point."` text, and a `+Inf` weight yielded `Infeasible { ConstraintNonUnique }`, sending a user to edit constraints that were never at fault.

   Executable pins, one per reclassified caller:

   | reclassified caller | what it now returns | pin |
   |---|---|---|
   | `solve_core` (both objective-validation sites) | `NoProgress`, naming the cause | `non_finite_objective_fold_at_feasible_initial_returns_no_progress` |
   | `CpSatSolver::solve_ranked_with_budget` | drops the model rather than heaping a `NaN` | `a_non_finite_objective_fold_falls_back_instead_of_corrupting_the_heap` (whole-ranking fallback), `one_model_whose_fold_overflows_is_dropped_while_its_siblings_still_rank` (the PARTIAL case: one model dropped from a non-empty ranking, leaving a hole in the enumeration-index sequence that the closing `debug_assert_eq!` must still hold across) |
   | `ConstraintCostFunction::cost` | folds to `UNDEF_OBJECTIVE_PENALTY`, which for a `-Inf` fold inverts that point of the surface from global attractor to most repellent | `cost_function_penalizes_a_non_finite_objective_fold`, with `cost_function_leaves_a_finite_objective_cost_byte_identical` as the I1 positive control |
   | `score_solution` → `rank_single` / the multistart loop / `verify_uniqueness` | `None`, so the OPTIMALITY VERDICT changes: `BestFound` + `Some(inf)` becomes `FeasibilityOnly` + `None` (and `classify_uniqueness` takes `_ => NonUnique` where it could have reported `IncumbentSuboptimal`) | `a_non_finite_fold_reranks_a_solved_candidate_as_feasibility_only` |

   The cpsat pin was added after review observed that the five `eval_objective_set` unit cases reached the *more severe* cpsat site only by transitive argument, so a future second scoring path could re-open the debug-build panic with nothing failing; its partial-case sibling and the `score_solution` row were added by the 2026-09-16 amendment, which found the fourth caller unenumerated and its user-visible reclassification unasserted. `classify_uniqueness`'s arm needs a two-basin fixture and is recorded here rather than pinned. The `NoProgress` causes — an undefined TERM, a non-finite TERM, and a non-finite FOLD of finite terms — are reported *apart*, via a structured `ObjectiveAbstention` rather than one disjunctive sentence, so a reader and a test can tell which fired; the `solve_core` pin asserts the WHOLE reason string against `ObjectiveAbstention::NonFiniteFold.reason()`, which is what makes that discrimination three-way rather than merely "not `Undefined`".

   **Corrected census (measured on branch base 2026-08-20).** Task 5159's description asserted "~11 additional PRODUCTION sites … all currently guarded". Both halves are wrong. It was **stale** — it missed `crates/reify-constraints/src/solver.rs` entirely, and every line number it cited had drifted (`engine_build.rs` 10696/10760 → 12621/12685; `persistent_cache.rs` 1224 → 1228). And its central claim is **false**: 7 of the 14 gate-visible out-of-scope sites are *not* provably NaN-safe. Measured by copying the gate to a scratch file, inserting each candidate crate's pathspec, and running it — which is what separates a real match from one the `#[cfg(test)]` skipper already exempts. Gate-visible counts: reify-stdlib 7, reify-eval 4, reify-ir 2, reify-constraints 1. **CORRECTED 2026-08-27 (task #6377): the reify-constraints count is 2, not 1.** This census missed `crates/reify-constraints/src/cpsat.rs` (`impl Ord for ScoredModel`, production — that file's first `#[cfg(test)]` is well below it) entirely — the same staleness failure mode this decision already documents for 2026-07-09, recurring six weeks later in the census that was written to correct it. Found by the very method this paragraph prescribes: inserting `'crates/reify-constraints/*.rs'` into a scratch copy of the gate and running it reports **two** sites, `solver.rs` and `cpsat.rs`. The missed site was also the **more severe** of the two (see the evidence bullet below).

   *Caveat, and the reason this record exists: line numbers drift — the 2026-07-09 set went stale in six weeks unnoticed. **The file-level record below is what is authoritative**; treat every `:NNN` as a 2026-08-20 hint, not an identifier.*

   **A. NOT provably NaN-safe (7 at census, 8 in truth; 2 remain)** — these are why widening in 2026-08 was not honestly executable. Task #6376 hardened the four reify-stdlib rows (`analysis.rs:194`, `:222`, `matrix.rs:223`, `:239`), which therefore leave class A. Task #6377 then hardened the reify-constraints rows — `solver.rs:2763` **and the uncensused `cpsat.rs` site**, which is why the true class-A count was 8, not 7 — and they leave it too; **one** fail-closed guard discharged both, because both consume `eval_objective_set`. The two rows below are what is left, and both are reify-eval's:

   | site | what it orders | really the idiom? | provably NaN-safe? | guard citation |
   |---|---|---|---|---|
   | `reify-eval/src/engine_build.rs:12621` | dot-product projection sort (nearest-3 shell/tet nodes) | yes | **no** | `iface.normal` is finite-guarded at `:12591-92`, but `nodes[..]` is not |
   | `reify-eval/src/engine_build.rs:12685` | nearest-node distance sort | yes | **no** | unguarded at every level; `dist3_sq` can even *manufacture* NaN from infinities (`inf - inf`) |

   Evidence for the four load-bearing rows (each kept after resolution as the record of why it was a hazard):

   - **`analysis.rs:222`** — *RESOLVED by task #6376; kept as the record of why it was a hazard.* It was confirmed reachable in production, not hypothetical. `compute_eigenvalues_3x3` has exactly two returns (`:195`, `:223`), **both `Some(..)`** — it can never return `None`. `crates/reify-expr/tests/field_reductions_tests.rs:3442` already documents that `compute_eigenvalues_3x3([NaN; 9])` returns `Some([NaN, NaN, NaN])`. An all-NaN window (the out-of-solid sentinel the FEA elaborator emits) takes this branch, because `NaN <= 1e-30` is false; `.clamp(-1.0, 1.0)` at `:212` propagates NaN rather than trapping it.
   - **`matrix.rs:239`** — *RESOLVED by task #6376; kept as the record of why it was a hazard. This site was missed by task 5159's plan-time table and was classified during implementation.* The branch guard at `:235`, `complex_eigs.iter().all(|c| c.im.abs() <= 1e-9 * (c.re.hypot(c.im) + 1.0))`, does reject NaN in the ordinary case: any NaN in `im`, or a NaN `re` with finite `im`, makes the comparison false and returns `Value::Undef`. It has one **measured** hole: `f64::NAN.hypot(f64::INFINITY)` is `inf` (verified by direct execution), so for `re = NaN, im = ±∞` the predicate reads `inf <= inf` → **true**, and a NaN real part reaches the sort. Whether nalgebra's `complex_eigenvalues()` can actually emit that `(NaN, ±∞)` pair was **not** demonstrated — so this is "not provably safe with a narrow, reachability-unproven hole", strictly weaker than `:223`. Noted also: the `eigenvalues` builtin applies **no input finiteness guard at all** (`rank2_components` checks shape and dimension only; `matrix.rs`'s single `is_finite` at `:261` belongs to the *other*, `complex_eigenvalues`, builtin).
   - **`solver.rs:2763`** — *RESOLVED by task #6377; kept as the record of why it was a hazard.* The diagnosis below was right. The comment directly above it (`:2756-2760`) claims `eval_objective_set` "already filters out" NaN so `unwrap_or(Equal)` is "never actually exercised". **That comment is false.** The `.filter(|v| v.is_finite())?` at `:1413` is **per-term, on `v`**; the accumulator returned at `:1419` (`acc += term.weight * v`, `:1415-1416`) is never re-checked, and `term.weight` is an unvalidated public field (`crates/reify-ir/src/constraint.rs:84`, `:240`). A NaN or infinite weight yields a NaN `acc` that reaches this sort.

     The fix is resolution (i), fail-closed at the fold (`if !acc.is_finite() { return Err(..) }`), **not** resolution (ii), compile-time `term.weight` validation. Weight validation alone would have left a path open while looking closed: with **every weight finite and positive** — exactly what such a check would enforce — `term.weight * v` can still overflow to ±Inf, and a `+Inf` `Minimize` term plus a `-Inf` `Maximize` term folds to `inf - inf` = **NaN**. Only a guard on the ACCUMULATOR covers that. The same guard discharged the uncensused `cpsat.rs` site at the same time, because `ScoredModel.score` is only ever an `eval_objective_set` result — which is why one function, not two sorts, was the right place to fix this.

   - **`cpsat.rs` (`impl Ord for ScoredModel`)** — *MISSED by the 2026-08-20 census; classified and RESOLVED by task #6377.* Strictly worse than `solver.rs:2763`'s silent mis-rank, and the reason the miss mattered. A NaN `score` (1) makes `impl Ord`/`impl Eq` violate their own contracts inside a `BinaryHeap`, so eviction picks the wrong victim; (2) sends the running best/ties tally to its `_` arm on **every** subsequent model, because NaN compares false both ways, degrading `best` from "the minimum seen" to "the last score seen"; and (3) then trips that function's own `debug_assert_eq!` (`Some(NaN) == Some(NaN)` is `false`) — a **reachable debug-build panic**, not merely a wrong ranking.

   **B. Provably NaN-safe, honestly annotatable today (5; 3 now ANNOTATED).** Task #6376 carried the widening into reify-stdlib, so `matrix.rs:283`, `:284` and `stackup.rs:589` now carry real `// nan-safe:allow` escapes rather than merely being eligible for them. The `stackup.rs` rationale is deliberately phrased "never NaN", not "always finite" — a pathological overflow to ±Inf remains possible and remains totally ordered by `partial_cmp`, which is all that site needs; claiming "finite" would be subtly false, and a rationale a reader cannot trust is exactly what turns this escape into a rubber stamp. The two reify-eval entries stay eligible-but-unannotated (that crate is still out of scope). `matrix.rs:283` and `:284` (explicit `is_finite` early-return at `:261`); `stackup.rs:589` (`validate_dimensioned_scalar`, `helpers.rs:238`); `persistent_cache.rs:1228` (`eviction_score` is structurally finite); `warm_pool.rs:449` (clamped at `:371-375`, the sole `PoolEntry` construction site). These are the sites a widening *could* annotate truthfully.

   **C. Gate false positives — not the hazard at all (2).** Both live in `impl Ord for SampledField` in `crates/reify-ir/src/value.rs` — one in its nested `cmp_floats` helper, one in the `axis_grids` leg — and read `.map(|(x, y)| x.total_cmp(y)).find(|o| !o.is_eq()).unwrap_or(Ordering::Equal)`: the `unwrap_or` defaults an **exhausted `Iterator::find`**, not a `partial_cmp`. They already use the sanctioned fix. See G below.

   **D. Already exempt (1).** `reify-stdlib/src/fea.rs:5424` sits inside that file's `#[cfg(test)] mod tests` (opened at `:1911`) and is correctly skipped by the gate's own test-module skipper.

   **Why KEEP-SCOPED follows.** Task 5159 offered "extend `SCOPE_PATHSPECS` … and annotate each guarded site with `// nan-safe:allow — <reason>`". Class A makes that not honestly executable: 7 of the sites are **not** guarded, so widening today forces either (a) 7 **false** `nan-safe:allow` rationales — which destroys the escape's only value, that a reader can trust the stated reason, converting a safety gate into a rubber stamp — or (b) 7 fail-closed fixes, which are E1–E5-class hardening spanning 3 crates. The task's own framing ("a scope/coverage decision, not new machinery") is therefore the argument for **deferring** the widening, not for performing it. Policy for the eventual fixes is decision 4's fail-closed-vs-`total_cmp` taxonomy; it is not restated here.

   **The scope RULE** (replacing the site list, so the next census has a criterion instead of a list to re-derive): the covered scope is the **physical/geometric numeric solve path**. Cache-eviction scores, warm-pool cost ordering, version/event ordering and IR `Value` ordering stay out — a mis-sorted eviction candidate costs a cache miss; a mis-sorted principal stress is a wrong engineering answer. Note this rule *reclassifies* `engine_build.rs:12621`/`:12685` as in-domain (see the corrected Out-of-scope bullet); they remain out of `SCOPE_PATHSPECS` only for the class-A reason above.

   **The widening trigger — FULLY FIRED (2026-08-27).** As stated: when the follow-up hardening lands, widen to `crates/reify-stdlib/*.rs` and `crates/reify-constraints/*.rs` and annotate the then-provably-safe class-B sites. Task #6376 fired the **reify-stdlib half** (2026-08-20); task #6377 fired the **`crates/reify-constraints/*.rs` half** (2026-08-27), discharging `tkt_0RSNHFG67K1G73BK4XJJK7CY9N`. Both named pathspecs are now in `SCOPE_PATHSPECS` and this trigger is discharged. It does **not** extend to reify-eval or reify-ir: those were never part of this trigger's wording, `tkt_0RSNHFTV5AHHX092ZBA6EF9CEE` still owns reify-eval's two class-A sites, and KEEP-SCOPED remains the live policy for both crates.

   Filed follow-ups — these are **curator ticket ids, not task ids**; the curator resolves them asynchronously, so look them up rather than assuming a task number. Four tickets, spanning **all 7** class-A sites (the whole point of listing them: the KEEP-SCOPED argument rests on "these fixes are owned", so an uncited hazard would read as a dropped one):

   | ticket | covers | class-A sites |
   |---|---|---|
   | `tkt_0RSNHF643224BNS68VK857YH6N` — **discharged by task #6376** | reify-stdlib | `analysis.rs:194`, `analysis.rs:222`, `matrix.rs:223` (3) |
   | `tkt_0RSNK3M5QXP0Q6JZ6490E9DP34` — **discharged by task #6376** | reify-stdlib — `matrix.rs:239` `hypot(NaN, inf)` hole | `matrix.rs:239` (1) |
   | `tkt_0RSNHFG67K1G73BK4XJJK7CY9N` — **discharged by task #6377** | reify-constraints `solve_ranked` | `solver.rs:2763` (1) — plus the uncensused `cpsat.rs` site this row did not know about; both closed by the one `eval_objective_set` guard |
   | `tkt_0RSNHFTV5AHHX092ZBA6EF9CEE` | reify-eval `engine_build` | `engine_build.rs:12621`, `:12685` (2) |

   `tkt_0RSNK3M5QXP0Q6JZ6490E9DP34` is separate from the reify-stdlib ticket above it because `matrix.rs:239` was missed by task 5159's plan-time table and classified only during implementation — after the reify-stdlib ticket had already been filed for 3 sites.

   **G. The accepted over-flag — canonical statement; the gate header and the (hJ) test block point here rather than restating it.** The class-C shape is a real false-positive class and is **retained deliberately**. Narrowing the matcher to require a nearby `partial_cmp` would trade a fail-safe false positive (cost: one annotation) for a possible false negative (cost: a silently-landed NaN hazard), and would lose the multi-line form the fragment match exists to catch (reify-eval's `modal_ops.rs` `frequency_ascending_order` is the live instance of that form). The escape's rationale for this shape is true and informative rather than a rubber stamp: `// nan-safe:allow — total_cmp already; unwrap_or defaults an exhausted find, not a partial_cmp`. The gate header's pre-5159 claim that "`f64::total_cmp` produces no `unwrap_or`, so the sanctioned fix is never flagged" is what class C disproves; the header now carries the corrected statement.

   **Executable baseline.** This decision is machine-checked, not only prose: `tests/infra/test_nan_safe_ordering_guard_wired.sh` block **(hJ)** pins the accepted over-flag and its escape, and block **(hK)** pins the exclusions — seven at census, **five** after task #6376 removed the two reify-stdlib entries and **four** after task #6377 removed the reify-constraints entry (each became false by design once its crate came into scope) — with an anti-vacuity control asserting the byte-identical hazard *is* flagged at a covered path. Task #6376 added the complementary block **(hL)**: the positive pin that reify-stdlib IS covered and that the escape still works there, so a crate that leaves the excluded set does not land in "pinned by nothing". Task #6377 added block **(hM)**, the same positive pin for reify-constraints — pinning **both** `solver.rs` and `cpsat.rs`, precisely so that pinning only the censused site could not re-create the blind spot that let `cpsat.rs` go unrecorded. `SCOPE_PATHSPECS`, this decision, and the (hK) pins are meant to fail together; a change that flips any (hK) assertion is the intended tripwire, and the reviewer should be sent to this census and the three tickets above before approving it. **Measured widening cost.** At census the gate scanned 121 files in ~1.5–1.8 s warm (3.8 s cold), and adding reify-stdlib + reify-ir + reify-constraints was *projected* to add **88** scan files (59 + 18 + 11) for a total of 209. Task #6376 fired the reify-stdlib half and **measured** the result rather than leaving the projection to go stale: **180 scan files** (121 + 59 — the stdlib projection was exactly right), gate green in ~4–6 s wall on a heavily loaded host, so treat that as an upper bound rather than a like-for-like successor to the ~1.5–1.8 s warm figure. Task #6377 fired the reify-constraints half and likewise **measured** it: **192 scan files**, up from a 181-file baseline immediately before the widening (the 180 measured on 2026-08-20 plus one file of ordinary tree growth in the already-covered crates). That is **+11** for reify-constraints — the projection was exactly right a second time. Only the reify-ir projection (+18) is left unmeasured, and it is still a projection, not a commitment to widen.

   **Re-sited 2026-12-03 by task #8876.** The h14 partition of `persistent_cache.rs` moved the class-B `eviction_score` sort site in `evict_over_cap` to `crates/reify-eval/src/persistent_cache/eviction.rs`, and the (hK) pin now names that file; the site stays outside `SCOPE_PATHSPECS`.


## Pre-conditions for activating

None — no upstream PRD/task gates this work. All referenced substrate (`ComputeOutcome::Failed`, `Severity::Info`, `DiagnosticCode`, `std::panic::catch_unwind`, `f64::total_cmp`) already exists and is wired on `main` today (verified: `ComputeOutcome::Failed` is already constructed at `elastic_static.rs:437,469`; `Severity::Info` already maps to LSP `DiagnosticSeverity::INFORMATION` at `crates/reify-lsp/src/convert.rs:148`). G3 (assumed-substrate) is **N/A beyond this** — no novel `.ri` grammar or new-endpoint assumptions in any of the four scopes.

## Cross-PRD relationship

| Other PRD/task | Direction | Seam mechanism | Owner | Status |
|---|---|---|---|---|
| Task **#5023** (async-recalc Phase A, deferred bookmark) | consumes | `ComputeOutcome::Failed` from the panic boundary (D1) — "a background panic must become Failed freshness, never an eternal spinner" (5023's own metadata) | 5023 (downstream) | **wired** — real `add_dependency(5023, depends_on=D1)` added by this PRD's decompose |
| Task **#5023** | supersedes | The LSP hint diagnostic (C2) — 5023's per-constraint computing/not-evaluated state design subsumes the hint; cited as C2's superseding consumer, no dependency edge (5023 doesn't depend on C2 to be buildable) | 5023 (downstream) | reference-only |
| `docs/prds/reify-eval-fea-decomposition.md`, task **#4935** ("B — create reify-eval-fea") | contested (file relocation vs. in-place edit) | Task 4935 is **pending now** (not deferred — the M-gate flip-condition already cleared 2026-07-03; the PRD doc's own status line is stale) and its declared file set moves `crates/reify-eval/src/{compute_targets/mod.rs, compute_targets/elastic_static.rs, modal_ops.rs, engine_compute.rs}` wholesale to a new `reify-eval-fea` crate. This collides structurally (not just contends-for-the-lock) with A1, D1-D9, E4, E5 — a *move*, unlike an ordinary same-file edit, can leave those tasks' `metadata.files` anchors pointing at a path that no longer exists. (Ordinary same-file edit contention from ~11 *other* unrelated pending/in-progress tasks touching these same files — 4039, 4351, 4744, 4828, 4880, 4909, 4944, 4951, 4996, 5002, 5030 — is normal narrow-lock-orchestrator business and is *not* treated specially here.) | this PRD's decompose wires `add_dependency(4935, depends_on=<each of A1,D1-D9,E4,E5>)` so the relocation carries the hardened code across instead of racing it | **wired** at decompose time |
| Task 4876 (gmsh segfault) / kernel-seam-contracts PRD (concurrent session) | reference only | Explicitly out of scope here (see below); no seam owned by this PRD | kernel-seam-contracts | n/a |

No contested-ownership pair from `docs/architecture-audit/phase-3-breadcrumb-map.md` §3 is touched.

## Contract (B+H — blast radius ≥3 crates: reify-eval, reify-cli, gui/src-tauri, reify-lsp, reify-solver-elastic, reify-kernel-gmsh, scripts/verify infra; mechanism count well over 8; FEA is a named load-bearing seam)

### C1 — `MorphRegistration` + `register_production_compute_fns`

```rust
// crates/reify-eval/src/compute_targets/mod.rs (beside register_compute_fns)
pub enum MorphRegistration {
    Enabled(fn(&mut crate::Engine)),
    Unavailable { reason: &'static str },
}

impl crate::Engine {
    pub fn register_production_compute_fns(&mut self, morph: MorphRegistration) {
        register_compute_fns(self);
        crate::register_shell_extract_compute_fns(self);
        match morph {
            MorphRegistration::Enabled(f) => f(self),
            MorphRegistration::Unavailable { reason } => {
                debug_assert!(!reason.is_empty(), "Unavailable reason must be non-empty");
                tracing::debug!(reason, "mesh-morph producer not registered on this Engine");
            }
        }
    }
}
```
Invariant: calling this twice on the same `Engine` panics (inherited from `register_compute_fns`'s existing duplicate-registration guard, `compute_targets/mod.rs:89`) — callers must call it exactly once, immediately after construction, exactly as today's three bundlers do.

### C2 — panic-boundary conversion

```rust
// crates/reify-eval/src/engine_compute.rs, invoke_compute_trampoline body
let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
    f(value_inputs, realization_inputs, options, prior_warm_state, cancellation)
}));
match result {
    Ok(outcome) => outcome,
    Err(payload) => ComputeOutcome::Failed {
        diagnostics: vec![Diagnostic::error(format!(
            "compute trampoline '{target}' panicked: {}",
            panic_payload_message(&payload)
        ))],
        structured_detail: vec![],
    },
}
```
`AssertUnwindSafe` is sound here: every argument is a shared reference (`&[Value]`, `&Value`, `Option<&OpaqueState>`, `&CancellationHandle`); none are mutated across the unwind boundary. The default Rust panic hook still prints to stderr (not suppressed) — the behavioral floor is "process survives with a diagnostic," not "silent"; suppressing the hook would also hide genuine-bug backtraces needed for debugging (resolved decision, not reopened per-task).

### C3 — Result-refactor error type

```rust
// crates/reify-eval/src/compute_targets/elastic_static.rs
enum FeaValueShapeError {
    ExpectedStructureInstance { context: &'static str, got: String },
    ExpectedScalar { context: &'static str, got: String },
    ExpectedReal { context: &'static str, got: String },
    ExpectedList { context: &'static str, got: String },
    MissingField { context: &'static str, field: &'static str },
}
```
Every extract/classify helper returns `Result<T, FeaValueShapeError>`; the top-level gate (D9) collects the first error and renders it into the diagnostic naming the offending arg (G2(a)'s signal).

### C4 — NaN-ordering policy (tabulated in Sketch §4) is itself part of the contract — a future 6th/7th site in one of the five named crates/modules must pick one of {fail-closed guard, `total_cmp`} and state which, not add a third silent-`Ordering::Equal` pattern; the grep gate (F1) enforces the *absence* of the old pattern, not the *presence* of a specific new one.

## Boundary-test sketch

| Scenario | Preconditions | Postconditions (producer side) | Postconditions (consumer side) |
|---|---|---|---|
| CLI `reify build` on an FEA fixture | fixture has `solver::elastic_static` target | `register_production_compute_fns` called once at engine construction (A2) | morph producer registered too (drift-guard A5 green) |
| GUI loads an FEA fixture | GUI engine constructed via `from_engine` | same bundler call (A3) | morph-producer registration present — the esc-2962-66-class gap closed |
| `reify test` on a `.ri` module with `@test` FEA assertions | test engine via `build_test_engine` | bundler called with `MorphRegistration::Unavailable{reason}` (A4) | FEA assertions evaluate against real solve output, not Undef fallback (pre-existing behavior preserved, not regressed) |
| LSP opens an FEA-bearing `.ri` file | new FEA fixture (C1) | trampoline-free `Engine::new`, undocumented today → documented + locked | hint diagnostic (C2) appears once per FEA constraint, `Severity::Info`, no keystroke-time solve |
| `reify build` fed `Value::Undef` for `solve_elastic_static`'s `material` arg | no trampoline registered issue — registration present, input malformed | `invoke_compute_trampoline` catches the panic (D1) | exits 1 with a `Failed`-shaped diagnostic, no backtrace/crash |
| Same, post D9 | D2-D9 landed | `classify_material` returns `Err`, gate returns `Failed` before reaching the panic-based helper at all | diagnostic **names** `material` specifically (upgrade over D1's generic message) |
| Corrupt VolumeMesh feeds `find_closest_anchor` a NaN candidate distance | mesh has a NaN vertex (upstream pathology) | E1's finite-guard excludes the candidate + warns | no silent mis-attribution; `RUST_LOG` shows the warn |
| A future PR adds a new unguarded `partial_cmp(...).unwrap_or(Ordering::Equal)` in `reify-solver-elastic` | F1 landed | grep gate fails the lint step | PR author sees the failure before merge, not a NaN bug months later |

The integration-gate leaf for scope 3 is **D9** (names this boundary-test sketch's 5th/6th rows as its signal); for scope 1, **A5**; for scope 4, **F1**.

## Decomposition plan

Labels are intra-batch (Greek/alphanumeric); real task IDs assigned at decompose time. `files` are the exact narrow anchors verified against `main` @ 2026-07-06.

### Scope 1 — canonical constructor (INV-FEA-1)

- **A1** — Define `MorphRegistration` + `Engine::register_production_compute_fns` in `crates/reify-eval/src/compute_targets/mod.rs`; add the "NO compute trampolines registered" rustdoc to `Engine::new`/`Engine::with_registered_kernel`. *Intermediate* (unlocks A2/A3/A4). Files: `crates/reify-eval/src/compute_targets/mod.rs`, `crates/reify-eval/src/lib.rs`.
- **A2** — Migrate `reify-cli`'s `register_compute_trampolines` (`crates/reify-cli/src/main.rs:1229-1241`) to delegate to A1, passing `MorphRegistration::Enabled(reify_mesh_morph::register_morph_producer)`. Depends: A1. *Intermediate* (unlocks A5). Files: `crates/reify-cli/src/main.rs`.
- **A3** — Migrate GUI's `EngineSession::from_engine` (`gui/src-tauri/src/engine.rs:1031-1042`) to delegate to A1, same `Enabled(...)` variant — **this is the actual esc-2962-66-class fix** (closes the missing morph-producer gap). Depends: A1. *Intermediate* (unlocks A5). Files: `gui/src-tauri/src/engine.rs`.
- **A4** — Migrate `reify-eval`'s `test_runner::build_test_engine` (`crates/reify-eval/src/test_runner.rs:109-114`) to delegate to A1, passing `MorphRegistration::Unavailable{reason: "reify-mesh-morph is a dev-only dep of reify-eval (task 4744) — a normal dep back would cycle"}`. Depends: A1. *Intermediate* (unlocks A5). Files: `crates/reify-eval/src/test_runner.rs`.
- **A5** — Grep-based architecture test + `scripts/check-compute-trampoline-registration.sh` wired into `scripts/verify.sh`'s lint step (mirrors `check_event_inventory.sh`), asserting all three known call sites delegate to `register_production_compute_fns` and no fourth undelegated bare-`Engine::new`-plus-manual-registration site exists. Depends: A2, A3, A4. **Leaf.** User-observable signal: **G2(c)** — "the architecture test fails if a fourth engine-construction site bypasses the bundler" (verified by temporarily reverting one migration in CI-local testing during task execution). Files: `scripts/check-compute-trampoline-registration.sh` (NEW), `tests/infra/test_compute_trampoline_registration_wired.sh` (NEW), `scripts/verify.sh`.

### Scope 2 — LSP posture (INV-FEA-1)

- **C1** — Document the LSP's trampoline-free posture (mirror `cmd_check`'s comment at `crates/reify-cli/src/main.rs:450-471`) in `crates/reify-lsp/src/diagnostics.rs`; author an inline FEA-bearing `.ri` source fixture (LSP tests use inline `&str`, not files — no shared helper needed unless C2 wants one); add a locking test mirroring `check_fea_violated_constraint_is_not_gated` (`reify-cli/tests/harness_cli/cli_build_fea.rs:147`) asserting the FEA constraint surfaces as `Indeterminate`/no-violation under the LSP's engine. **Leaf.** User-observable signal: a committed test pins that an FEA-bearing `.ri` file produces no false violation/false pass under `compute_diagnostics` — the documented-posture contract itself, locked. Files: `crates/reify-lsp/src/diagnostics.rs`.
- **C2** — Add the hint diagnostic: an FEA-dependent constraint that is `Indeterminate` gets a `Severity::Info` diagnostic ("FEA constraint not evaluated in editor — run `reify test`"), once per document per constraint (dedup by constraint id). Cite task **#5023** as the superseding long-term consumer in the task text. Depends: C1 (reuses its fixture). **Leaf.** User-observable signal: **G2(b)** — "an FEA-bearing `.ri` open in the LSP shows the hint diagnostic on its FEA constraint (was: nothing)." Files: `crates/reify-lsp/src/diagnostics.rs`.

### Scope 3 — panic boundary (INV-FEA-2)

- **D1** — `catch_unwind` wrapper at `invoke_compute_trampoline` (`crates/reify-eval/src/engine_compute.rs:102-119`) per Contract §C2 + regression tests feeding `Value::Undef` at each positional arg of `solve_elastic_static_trampoline` in turn, asserting `ComputeOutcome::Failed`, never a panic. **Leaf** (independent of D2-D9). User-observable signal: `reify build`/`reify eval` on a fixture that trips a compute-trampoline panic exits 1 with a `Failed`/error diagnostic instead of a Rust panic backtrace + process abort. Files: `crates/reify-eval/src/engine_compute.rs`.
- **D2** — Result-ify the primitive SI/Real leaf extractors: `extract_scalar_si`, `scalar_si_field`, `real_field`, `extract_point3_si`, `extract_vec3_si` (all in `elastic_static.rs`, corrected anchors: 3496-3515, 3520-3539, 3684-3695ish, 3696-3708ish, 3741-3749) → `Result<_, FeaValueShapeError>`; shim call sites with `.unwrap_or_else(|e| panic!("{e}"))` to preserve today's exact panic behavior until D9 removes the shims. *Intermediate* (unlocks D5, D6, D7, D9). Files: `crates/reify-eval/src/compute_targets/elastic_static.rs`.
- **D3** — Result-ify `extract_material` (3709-3738) → `Result<IsotropicElastic, FeaValueShapeError>`; shim its one call site (in `classify_material`). *Intermediate* (unlocks D7). Files: `crates/reify-eval/src/compute_targets/elastic_static.rs`.
- **D4** — Result-ify `extract_zone_process_params` (3546-3577) → `Result<ZoneProcessParams, FeaValueShapeError>`; shim its one call site (in `classify_material_as_printed_zones`). *Intermediate* (unlocks D6). Files: `crates/reify-eval/src/compute_targets/elastic_static.rs`.
- **D5** — Result-ify `anisotropic_material_from_value` (3585-3681) → `Result<AnisotropicMaterial, FeaValueShapeError>`, using D2's now-`Result` `scalar_si_field`/`real_field` via `?`; shim its 3 call sites (in `classify_material_as_printed_zones`). Depends: D2. *Intermediate* (unlocks D6). Files: `crates/reify-eval/src/compute_targets/elastic_static.rs`.
- **D6** — Result-ify `classify_material_as_printed_zones` (3446-3491), using D2/D4/D5 via `?`; shim its one call site (in `classify_material`). Depends: D2, D4, D5. *Intermediate* (unlocks D7). Files: `crates/reify-eval/src/compute_targets/elastic_static.rs`.
- **D7** — Result-ify `classify_material` (3365-3429), using D2/D3/D6 via `?`; shim its one call site (in `solve_elastic_static_trampoline`, line 478). Depends: D2, D3, D6. *Intermediate* (unlocks D9). Files: `crates/reify-eval/src/compute_targets/elastic_static.rs`.
- **D8** — Result-ify `extract_loads` (3788-3873) → `Result<([f64;3], Vec<PressureSpec>, [f64;3]), FeaValueShapeError>`; shim its one call site (line 501-502). *Intermediate* (unlocks D9), independent of D2-D7. Files: `crates/reify-eval/src/compute_targets/elastic_static.rs`.
- **D9** — Top-level validate-all-inputs gate: insert between the existing `AsPrintedZones`-Undef guard (457-470) and the `classify_material` call (478) — see Resolved decision 8 for exact placement — calling the now-`Result`-returning `classify_material` (D7), `extract_scalar_si` ×3 (D2), and `extract_loads` (D8), returning `ComputeOutcome::Failed` with a diagnostic naming the specific offending arg on the first `Err`, removing all D2/D3/D7/D8 shims. Depends: D2, D7, D8. **Leaf.** User-observable signal: **G2(a)** — `reify build` on an FEA fixture with a malformed/Undef input exits with a diagnostic naming the offending constraint/arg instead of a raw panic backtrace (the full-quality version; D1 delivers the crash-safety floor immediately, D9 delivers the naming quality). Files: `crates/reify-eval/src/compute_targets/elastic_static.rs`.

### Scope 4 — NaN ordering (INV-FEA-3)

- **E1** — Fail-closed guard at `find_closest_anchor` (`crates/reify-kernel-gmsh/src/mesh_boundary.rs:519-539`, unguarded `partial_cmp` at :537): finite-guard + `tracing::warn` + exclude non-finite candidates, mirroring the `through_thickness.rs:170-200` (#3178) template. **Leaf.** Signal: a regression test feeding a NaN candidate distance asserts the candidate is excluded (not silently ordered as equal) + a warn log line. Files: `crates/reify-kernel-gmsh/src/mesh_boundary.rs`.
- **E2** — Fail-closed guard at `mark_dorfler` (`crates/reify-solver-elastic/src/adaptive.rs:266-292`, unguarded `partial_cmp` at :273-278): finite-guard + `tracing::warn` once + treat non-finite indicators as zero-contribution/unmarked. **Leaf.** Signal: a regression test feeding a NaN indicator asserts it is never marked + a warn log line, and finite indicators still mark correctly. Files: `crates/reify-solver-elastic/src/adaptive.rs`.
- **E3** — `f64::total_cmp` at `TetSpatialIndex::build_recursive`'s median split (`crates/reify-solver-elastic/src/interpolation.rs:337-...`, unguarded `partial_cmp` at :387-391). **Leaf.** Signal: a regression test feeding a NaN centroid coordinate asserts the BVH build completes without panicking (deterministic ordering, not "correct" geometry — the contract is panic-freedom + determinism, documented as such). Files: `crates/reify-solver-elastic/src/interpolation.rs`.
- **E4** — Fail-closed guard at the modal frequency-ascending sort (`crates/reify-eval/src/modal_ops.rs:441-446`): finite-guard + `tracing::warn` + skip the corrective resort on non-finite input, preserving the eigensolver's own ascending-\|λ\| order. **Leaf.** Signal: a regression test feeding a NaN frequency asserts the resort is skipped (order preserved) + a warn log line. Files: `crates/reify-eval/src/modal_ops.rs`.
- **E5** — Fail-closed-with-`total_cmp`-fallback guard at `nearest_node` (`crates/reify-eval/src/modal_ops.rs:2784-2801`): finite-guard on `nodes`/`target` + `tracing::warn` + `total_cmp` for the actual pick (never a hard panic — see Resolved decision 5). **Leaf.** Signal: a regression test feeding a NaN node coordinate asserts a deterministic (not silently-Equal) pick + a warn log line. Files: `crates/reify-eval/src/modal_ops.rs`.
- **F1** — Grep-gate script `scripts/check-nan-safe-ordering.sh` (mirrors `check_event_inventory.sh`) asserting no unguarded `partial_cmp(...).unwrap_or(...Ordering::Equal...)` pattern remains in `reify-solver-elastic`, `reify-kernel-gmsh`, `reify-fdm`, `reify-shell-extract`, `reify-mesh-morph`, or `reify-eval`'s `compute_targets/`+`modal_ops.rs`; wired into `scripts/verify.sh`'s lint step + `tests/infra/test_nan_safe_ordering_guard_wired.sh`. Depends: E1, E2, E3, E4, E5 (gate must start clean). **Leaf.** Signal: the boundary-test sketch's last row — a synthetic unguarded site added to a scratch copy is caught by the gate during task execution; the committed gate fails CI on any future regression. Files: `scripts/check-nan-safe-ordering.sh` (NEW), `tests/infra/test_nan_safe_ordering_guard_wired.sh` (NEW), `scripts/verify.sh`.

**Cross-scope, out-of-batch edge:** `add_dependency(id=5023, depends_on=D1)` — wired at decompose time (5023 already exists as a deferred bookmark task; this PRD doesn't own filing it, only wiring the edge its own metadata calls for).

## Out of scope for this PRD

- `reify-constraints/src/solver.rs` tolerance constants (survey B5: inherent Nelder-Mead numerical tuning, not architecture — existing task-by-task pattern is correct). No tolerance work filed.
- Keystroke-time FEA solves in the LSP — rejected outright, not merely deferred.
- Task 4876 (gmsh segfault / attributed producer vertex-merging) — owned by the concurrent kernel-seam-contracts PRD; referenced only.
- NaN-ordering sites outside the survey's five named crates/modules found incidentally during the grep sweep (`reify-eval::persistent_cache.rs:1224`, `engine_build.rs:10710,10774`, `warm_pool.rs:449` — cache-eviction/version-ordering/event-ordering, not physical/geometric numeric domain) — noted for a possible future audit sweep, not filed here (scope discipline: the brief named specific crates/modules; expanding to all of `reify-eval` is a materially larger, un-ratified scope). **Revisited by Resolved design decision 9 (task 5159)**, which re-measured this set on 2026-08-20: the domain classification above holds for `persistent_cache.rs` (cache-eviction) and `warm_pool.rs` (cost ordering), but is **wrong for `engine_build.rs`** — those two sites are a dot-product projection sort and a nearest-node distance sort, both squarely physical/geometric. Decision 9 carries the corrected census and the current line numbers; the ones in this bullet have drifted.
- `reify-audit` `Pattern`-framework consolidation of the two new grep gates (Resolved decision 6) — a future task if a third such gate appears.
- Any work on `reify-eval-fea-decomposition.md`'s crate-split (deferred/measure-gated; noted only as a future re-verification trigger for this PRD's anchors).

## Open questions (surfaced but not decided in this session)

1. **Exact wording/format of the LSP hint diagnostic message and its dedup key.** Suggested resolution: `"FEA constraint not evaluated in editor — run `reify test`"`, keyed per-constraint by `ConstraintCheckEntry.id`/label pair (same identity `diagnostics.rs:190/236` already use to filter). Decide during task C2.
2. **`FeaValueShapeError`'s exact `Display` wording per variant** (used verbatim in D9's user-facing diagnostic). Suggested resolution: `"expected {expected} for {context}, got {got}"` shape, matching today's panic-message wording so the upgrade is additive (same information, no `panic!`/backtrace). Decide during task D9 (informed by D2-D8's variant choices).
3. **Whether `A5`/`F1`'s grep scripts should also self-test against a synthetic fixture directory (like PTODO's `tests/fixtures/ptodo/`) vs. a purely regex-based CI-time check with no fixture corpus.** Suggested resolution: no fixture corpus needed at this scale (3-4 known call sites / 5 known crates) — a direct grep over `git ls-files` is sufficient, matching `check_event_inventory.sh`'s own no-fixture precedent. Decide during A5/F1.
4. **Whether task #4935's relocation should instead proceed independently of this PRD** (i.e., whether the `add_dependency(4935, depends_on=...)` edge this PRD wires is the right call, vs. Leo preferring 4935 to run on its own schedule and accepting the re-verification cost if it lands mid-flight). Discovered during decompose, not author-mode — flagged here rather than stalling. Suggested resolution (implemented): gate 4935 on this PRD's file-touching tasks landing first, since a mechanical crate-move should carry finished hardening across rather than race it; the edge is a pure ordering constraint (no scope change to 4935) and is trivially reversible via `remove_dependency` if Leo disagrees. Revisit if 4935 sits blocked-on-this-PRD long enough to become its own friction point.
