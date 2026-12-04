# PRD: Shell Elements for Thin-Body Structural Analysis

**Status: SHIPPED (v0.4).** All 23 decomposition leaves are closed. Landed under this PRD: T1 #3008, T2 #3009, T3 #3010, T4 #3012, T5 #3013, T6 #3014, T7 #3016, T8 #3017, T9 #3019, T10 #3020, T11 #3021, T12 #3023, T13 #3024, T14 #3025, T15 #3027, T16 #3028, T17 #3030, T20 #3033 (producer side), T21 #3034, T22 #3035. Re-filed under `shell-extract-engine-bridge.md`, which owns the engine-integration half and carries its own Status (see the 2026-05-13 update): T18 #3031, T19 #3032, T23 #3036 and T20's engine-side fold-in. End-to-end example: `examples/shells/thin_walled_bracket.ri` (#3599). **What this stamp does not claim** (measured on main `416275d54e`, 2026-10-12): the production FEA shell route (`solve_elastic_static_trampoline` → `classify_shell` → `solve_shell_static`) classifies by the scalar ratio `height / min(length, width)`, solves a plate synthesized inside `reify_solver_elastic::solve_flat_plate_shell`, and accepts isotropic materials only, and the body-argument overload (#4870) is forced onto the tet route. Running the shell route on a real body's voxel-medial mid-surface is #5119; the voxel-resolution follow-ups recorded in §Updates are #6988, #6989, #7662 and #8212; element work after the decomposition is #3392 (flat-facet MITC3+) and #4065 (degenerated-shell substrate #4068, ANS membrane #4069). None of these is a leaf of this decomposition. Sibling to v0.3 linear-elastostatic FEA; filed 2026-05-02 from FEA PRD spillover; design resolved and decomposed 2026-05-05; shipped-status recorded 2026-10-12. **The body below is the AS-AUTHORED design record:** the 2026-05 pre-implementation design, retained as provenance for why the decomposition was shaped as it was — its sections are not current statements of fact. **LIVE — maintained, must stay true:** the two 2026-09 §Updates bullets (`MeshToVoxelOptions`' rustdoc and the `shell_voxel_resolution_window.rs` / `medial_resolution_window.rs` tests defer to the 2026-09-18 one, and both carry live follow-up cites); the 2026-12-02 §Updates bullet (task 9567: the measured curved-versus-flat table, the corrected benchmark models and the curved-body routing decision, which `shell_benchmarks.rs` and its comparison test cite as their authority); the 2026-12-03 §Updates bullet (task 10999: the drilling stabilization's formulation, penalty law and measured tables, which `elements/shell_drilling.rs` cites as its rationale); the design rationale of the "Auto-classification by default" (`shell_threshold`), "Stress through thickness" and "BC framework" paragraphs of §Resolved design decisions, which stdlib `solver_elastic.ri` / `fea_multi_case.ri` and `reify-stdlib`'s `supports.rs` cite as their authority (for the shipped shapes, those declarations are authoritative, not this prose); and §Out of scope. **AS-AUTHORED — everything else**, including the two 2026-05 §Updates bullets. Record new findings as a new dated §Updates bullet; do not "refresh" the as-authored half. Main moves fast — cite-by-symbol; re-locate lines at implementation time.

## Updates

- **2026-12-03 (task 10999 — facet-normal drilling stabilization for the three-node shell elements):** Every three-node shell kernel (bare MITC3, flat MITC3+, and the degenerate, +ANS and +ANS+bubble family) now carries a drilling stabilization. This closes gap (6)(a) of the 2026-12-02 bullet (defect `followup:9567:0d22133184fffecd`): the twisted beam converges under refinement for all five kernels, and the degenerate family is no longer singular at 48×8. Every number below is a ratio of the response to the MacNeal-Harder reference.

  **(1) Formulation.** A Hughes-Brezzi penalty ½·γ·t·∫_A (θ_z − ω)² dA about each element's own facet normal. θ_z is the linear interpolant of the local drilling DOFs, ω = ½(∂u_y/∂x − ∂u_x/∂y) is the constant in-plane rotation of the CST membrane field, and the integrals are exact. A rigid motion has θ_z = ω, so the six rigid modes stay zero-energy, while a nodal rotation about the normal gains energy. One primitive, `accumulate_drilling_k` in `crates/reify-solver-elastic/src/elements/shell_drilling.rs`, serves all five kernels. The two flat kernels add it in their facet frame. The degenerate family builds it in the chord-facet frame at the mean nodal thickness and rotates it into its global K, so on a flat facet the degenerate element still equals flat MITC3+. Rejected alternatives: a nodal-normal penalty couples into each facet's bending rotation (task 9567 measured flat MITC3+ over-stiffened to 0.657 at 12×2); a plain diagonal spring penalizes rigid rotations; a mean-deviation penalty k·(θ_z,i − θ̄_z)² leaves the slowly varying "every node rotates about its own normal" mode at O(h²) stiffness, which is the mode behind the drift.

  **(2) Penalty law.** γ = G·min(1, β·t²/A) with β = `DRILLING_PENALTY_SCALE` = 0.01. Uncapped, the per-element drilling stiffness γ·t·A = β·G·t³ follows the element's bending stiffness, so the penalty has the same relative strength on thin and thick shells. It is capped at the classical Hughes-Brezzi γ = G, which binds only where A < β·t².

  **(3) Why not another law** (architect prototype, task 10999). A uniform γ = α·G does not work: flat MITC3+ needs α ≥ 0.1 to converge on the twisted beam (α = 0.01 gives 1.003 / 1.020 / 1.028), but α = 0.1 drops the hemisphere 8×8 flat MITC3+ from 0.939 to 0.825, below the [0.85, 1.05] band (0.454 at α = 1), and α = 0.01 already flips the routing tripwire on the 4×4 pinched cylinder (flat 0.215 vs stack 0.269). A larger β does not work either: β = 1 flips the tripwire (pinched 4×4 0.2537 vs 0.2699), and β = 0.1 moves the pinched 16×16 flat MITC3+ from 0.884 to 0.858.

  **(4) Twisted beam after stabilization** (F_y tip load, reference 5.424e-3; the benchmark's analytic helicoid directors):

  | Mesh | bare MITC3 | flat MITC3+ | degenerate | +ANS | +ANS+bubble |
  |---|---|---|---|---|---|
  | 12×2 | 1.0197 | 1.0214 | 0.9717 | 0.9846 | 1.0863 |
  | 24×4 | 1.0110 | 1.0113 | 0.9907 | 0.9917 | 1.0497 |
  | 48×8 | 1.0015 | 1.0016 | 0.9961 | 0.9962 | 1.0268 |

  Every refinement step reduces every kernel's error.

  **(5) Curved benchmarks re-measured** (β = 0.01; the corrected models of the 2026-12-02 bullet, dense-LU solve):

  | Benchmark (reference) | Mesh | bare MITC3 | flat MITC3+ | degenerate | +ANS | +ANS+bubble |
  |---|---|---|---|---|---|---|
  | Pinched cylinder (1.8248e-5) | 4×4 | 0.1380 | 0.2841 | 0.1326 | 0.1652 | 0.2701 |
  | | 8×8 | 0.4818 | 0.6556 | 0.5259 | 0.5536 | 0.5667 |
  | | 16×16 | 0.8119 | 0.8759 | 0.8607 | 0.8520 | 0.8652 |
  | Scordelis-Lo roof (0.3024) | 4×4 | 0.7107 | 0.7382 | 0.4653 | 0.7478 | 0.7643 |
  | | 8×8 | 0.8817 | 0.8809 | 0.8335 | 0.8807 | 0.8815 |
  | | 16×16 | 0.9703 | 0.9704 | 0.9610 | 0.9684 | 0.9685 |
  | Hemisphere (0.0940) | 4×4 | 0.0502 | 0.6730 | 0.0120 | 0.3707 | 0.3884 |
  | | 8×8 | 0.3427 | 0.9389 | 0.1628 | 0.9235 | 0.9255 |
  | | 16×16 | 0.8410 | 0.9759 | 0.7449 | 0.9757 | 0.9762 |

  The evidence behind the routing decision is unchanged: flat MITC3+ is still strictly closer to the reference than the stack on the pinched cylinder and the hemisphere at 4×4 and 8×8; the two are within 0.011 at 16×16; on the roof they are within 0.03 at every mesh.

  **(6) Flat plates under transverse load are unchanged.** On a flat facet the drilling block touches only (u_x, u_y, θ_z), and the transverse block (u_z, θ_x, θ_y) does not see it. `solve_flat_plate_shell` keeps its θ_z pins, and they leave its response unchanged: removing them gives bit-identical output (measured on its two unit-test plates: 339 CG iterations and the same peak von Mises either way). The pins are harmless only for a purely transverse load on a flat plate. Under an in-plane load, or on a curved body, a θ_z pin turns the penalty into a spring on the membrane rotation ω and stiffens the response, so neither the curved route (#5119) nor an in-plane load case may copy them.

  **(7) Known caveat.** Below the cap the penalty does not vanish under refinement of a thin curved mesh. That accounts for the shift of at most 0.01 in flat MITC3+ on the 16×16 pinched cylinder (0.884 → 0.876) and roof (0.978 → 0.970).

  **(8) Enforcing artifacts** (cite by symbol): in `crates/reify-solver-elastic/tests/shell_benchmarks.rs`, `twisted_beam_converges_to_the_reference_under_refinement_for_every_shell_kernel` (the defect reproducer) and `flat_plate_cantilever_displaces_in_load_direction_with_or_without_drilling_pins`; in `src/shell_assembly.rs`, `every_shell_element_resists_a_nodal_drilling_rotation_about_its_facet_normal` and `degenerate_element_has_no_spurious_zero_energy_modes` (the free curved element's kernel is exactly the 6 rigid modes); and the unit tests of `src/elements/shell_drilling.rs`.
- **2026-12-02 (task 9567 — curved stack re-measured against metric-correct flat MITC3+; routing decision):** The curved degenerate stack does not improve on flat-facet MITC3+, and curved bodies route to flat MITC3+. Measured on main with the corrected benchmark models below; every number is a ratio of the tip/response value to the MacNeal-Harder reference.

  **(1) Context.** #9559 (merged `c334ddfc7d`) gave the flat elements' transverse shear its in-plane metric. Every curved-versus-flat comparison made before it was measured against a shear-locked flat baseline.

  **(2) Benchmark-model corrections that landed with this bullet** (`crates/reify-solver-elastic/tests/shell_benchmarks.rs`). Three fixture defects had distorted every reference ratio the file produced: the hemisphere quarter model now loads P/2 at BOTH symmetry-plane points (+F_x at (R,0,0), −F_y at (0,R,0)); it applied P/4 at one, which converges to about 0.27 of the reference. The pinched-cylinder octant's end diaphragm is now in-plane rigid with the axial displacement free, as MacNeal-Harder specify; it was axial-pinned, which let the ring ovalize and made flat MITC3+ overshoot to 1.14 at 16×16. The pinched cylinder's z=0 mirror now pins θ_x = θ_y at every z=0 node, not only at the two corners. Scordelis-Lo and the twisted beam were unaffected.

  **(3) Measured ratios** (bare MITC3 / flat MITC3+ / degenerate / degenerate+ANS / degenerate+ANS+bubble, the last being "the curved stack"; analytic directors, the benchmarks' own meshes, dense-LU solve):

  | Benchmark (reference) | Mesh | bare MITC3 | flat MITC3+ | degenerate | +ANS | +ANS+bubble |
  |---|---|---|---|---|---|---|
  | Pinched cylinder (1.8248e-5) | 4×4 | 0.138 | 0.285 | 0.133 | 0.165 | 0.270 |
  | | 8×8 | 0.482 | 0.659 | 0.526 | 0.554 | 0.567 |
  | | 16×16 | 0.815 | 0.884 | 0.861 | 0.852 | 0.865 |
  | Scordelis-Lo roof (0.3024) | 4×4 | 0.711 | 0.739 | 0.465 | 0.748 | 0.765 |
  | | 8×8 | 0.883 | 0.882 | 0.834 | 0.881 | 0.882 |
  | | 16×16 | 0.976 | 0.978 | 0.962 | 0.970 | 0.970 |
  | Hemisphere (0.0940) | 4×4 | 0.050 | 0.676 | 0.012 | 0.371 | 0.388 |
  | | 8×8 | 0.343 | 0.939 | 0.163 | 0.924 | 0.926 |
  | | 16×16 | 0.841 | 0.976 | 0.744 | 0.976 | 0.977 |
  | Twisted beam F_y (5.424e-3) | 12×2 | 1.054 | 1.058 | 0.972 | 0.985 | 1.086 |
  | | 24×4 | 1.273 | 1.275 | 0.667 | 0.988 | 1.050 |
  | | 48×8 | 2.065 | 2.068 | singular | singular | singular |

  These numbers predate the 2026-12-03 drilling stabilization (task 10999). Its bullet's (4) supersedes the twisted-beam rows; the curved numbers moved by at most 0.008 (its (5)), which changes none of the conclusions in (4)–(5) below.

  On a flat facet with +z directors the degenerate, ANS and bubble elements each equal flat MITC3+ to 6.6e-16 relative (pinned at element level by `degenerate_flat_reduces_to_mitc3_plus_on_any_flat_triangle` in `shell_assembly.rs`), so the table compares the same element with and without curvature handling.

  **(4) Withdrawn statements.** (a) The 2026-05-12 bullet's "Locking-class accuracy on curved shells returns when 3392 lands" and the premise behind its widened bands: #3392 landed as flat-facet MITC3+, and flat MITC3+ reads 0.74 / 0.28 / 0.68 of the reference on the roof / pinched cylinder / hemisphere at 4×4, with the curved stack never meaningfully closer (within 0.03 on the roof, farther on the pinched cylinder and the hemisphere). (b) The "21–2200×" under-prediction figures in §Resolved design decisions (Element formulation) and in decomposition item 21: at 4×4 bare MITC3 is 1.4× / 7× / 20× under on the roof / pinched cylinder / hemisphere, and flat MITC3+ 1.35× / 3.5× / 1.5× under. (c) Any claim that the curved stack of #4068, #4069 and #4065 improves on flat MITC3+. On the pinched cylinder and the hemisphere the stack is stiffer, so farther from the reference, at 4×4 and 8×8 (tied on the hemisphere at 16×16); on the roof the two are within 0.03 at every mesh. The large curved-benchmark gaps that the test file attributed to "membrane locking that needs a curved element" are bare-MITC3 gaps.

  **(5) Decision.** Curved bodies route to flat MITC3+ (`shell_element_stiffness_mitc3_plus`, the element `solve_flat_plate_shell` already uses), and the degenerate stack (`shell_element_stiffness_degenerate`, `_ans`, `_ans_bubble`) gets no production route. On flat facets the two are the same element, so one element serves flat and curved bodies; the decision does not fork flat versus curved. The curved-body consumer is #5119. The stack would also need per-node directors from extraction, noisier than the analytic ones measured here.

  **(6) Open gaps.** (a) Non-planar meshes need a drilling stabilization before a refined curved route can be trusted. Both flat kernels drift upward on the twisted beam under refinement (1.05–1.06× at 12×2, 1.27× at 24×4, 2.07× at 48×8 of the reference) and the degenerate family is singular at 48×8 (two measurements of the analytic-director stack there disagreed, from −0.02 to +0.24 of the reference, i.e. no meaningful value). In scratch runs a 1e-6·k_max drilling penalty about the nodal normal restored the stack to 0.996 / 0.996 / 1.027 at 48×8 but left flat MITC3+ at 1.73, and a 1e-4 penalty brought flat to 1.002 at 48×8 yet over-stiffened it to 0.657 at 12×2. Hypothesis: a near-zero-energy drilling-rotation mode on non-planar meshes. Closed by #10999: see the 2026-12-03 bullet. The "drilling-contaminated" reason for leaving the twisted beam out of the curved-versus-flat comparison test predates that stabilization; the twisted beam now has its own refinement test. (b) The 4×4 pinched cylinder (flat MITC3+ 0.285) is the only curved benchmark on which flat MITC3+ reads below 0.5 at 4×4; the curved stack, at 0.270, does no better there. That is the fact decision gate #4136 weighs when it asks whether a higher-order element is wanted.

  **(7) Enforcing artifacts** (all in `crates/reify-solver-elastic/tests/shell_benchmarks.rs`; cite by symbol): `curved_stack_is_never_meaningfully_more_accurate_than_flat_mitc3_plus_on_curved_benchmarks` is a tripwire on the evidence behind (3)/(4c)/(5): a red means that evidence changed, so re-measure and revisit this decision and #4136; `hemisphere_flat_mitc3_plus_8x8_lands_within_the_macneal_harder_band` anchors the corrected hemisphere model to the published value; `pinched_cylinder_octant_symmetry_bcs_pins_rigid_diaphragm_and_mirror_dofs` pins the corrected pinched-cylinder BCs. No benchmark band was loosened.
- **2026-09-18 (task 6566 — shell voxel size: `thickness/3` retired, and the window has a CEILING):** This PRD's `thickness/3` figure is **withdrawn** in favour of a measured window of **`t/4` … `t/6`**, i.e. 4 to 6 voxels across the thinnest feature. The four body sites that carried the old number (Pre-conditions, Cost picture, Open design questions, item 17) now read `t/4`. Measured basis, all reproduced first-hand on the task branch: **(1) `t/3` is REFUSED by the producer, not merely discouraged.** `MeshToVoxelOptions::for_resolution(plate_100x100x1, TargetVoxelSize(t/3))` → `Err(RequestTooCoarse { requested_voxel_size: 0.3333…, min_extent: 1.0 })`. On any thin plate the smallest bbox extent IS the thickness, so `t/3` can never clear `MIN_FEATURE_VOXELS_ACROSS = 4`; the figure is unreachable end-to-end by construction. **(2) The medial extractor is NOT the reason.** `min_wall_thickness` measures a 3-voxel wall bit-exactly (error exactly `0.0`) at all eight sub-voxel alignments — task 7527's `min_wall_thickness_is_alignment_invariant` sweeps `SWEEP_THICKNESS_VOXELS = [3, 4, 5]`. The PRD's open question "does the walk yield a usable estimate at 1.5 voxels of half-thickness?" is therefore answered YES; it is the producer, not the walk, that rules `t/3` out. **(3) NEW — there is a CEILING, recorded nowhere before now.** `compute_medial_mask` discards any voxel with `|φ| > narrow_band_half_width_voxels × spacing` (default `3.0`), and that filter runs BEFORE the 7527 walk-direction step, so a wall's mid-plane voxel (at `|φ| = half-thickness`) is dropped before the ridge fallback can see it. A wall is measurable only while voxels-per-thickness ≤ `2 × narrow_band_half_width_voxels` = **6**. Measured (analytic slab, h = 1, eight alignments): `Measured` with error exactly `0.0` at all eight for vpt ≤ 6; `NoMeasurement` at all eight for vpt ≥ 8; alignment-dependent in between (vpt 6.5 measures at 5 of 8, vpt 7 at 1 of 8) and deliberately not relied upon. **Refining past `t/6` destroys the measurement rather than improving it** — the opposite of what "finer is safer" would suggest. **(4) The gap this does NOT close.** The producer ACCEPTS over-refinement: `TargetVoxelSize(t/8)` returns `Ok(0.125)`, and the extractor then returns `NoMeasurement` with no diagnostic naming over-refinement as the cause. Nothing connects `MIN_FEATURE_VOXELS_ACROSS` (reify-kernel-openvdb) to `narrow_band_half_width_voxels` (reify-shell-extract), and a user setting `ElasticOptions.shell_voxel_size` finer than `t/6` hits exactly this. Closing it needs a new `VoxelResolutionError` variant plus a policy call about whether the voxelizer should know its consumer's band at all (today it deliberately does not — adding the dependency would invert the layering), so it is filed as separate follow-up work (#7662). Enforcing artifacts landed with this update: `crates/reify-shell-extract/tests/medial_resolution_window.rs` (the extractor's upper edge, derived from the constant rather than hard-coded), `crates/reify-kernel-openvdb/tests/mesh_to_voxel_resolution_tests.rs::the_prd_thickness_over_three_voxel_size_is_refused_on_a_plate` (the producer's refusal of `t/3`), and `crates/reify-eval/tests/harness_kernel_realization/shell_voxel_resolution_window.rs` (the cross-crate bracket asserting the window is non-empty at all).
- **2026-09-01 (task 6560 — BRep→Voxel gate disposition):** The resolution clause of the "Pre-conditions for activating" OpenVDB bullet is now **satisfied**. `reify_ir::VoxelResolution` + `GeometryKernel::ingest_mesh_at_resolution` + `MeshToVoxelOptions::for_resolution` let a caller that knows its thinnest feature request `MinFeature(t)` and get `h = t/4` — finer than this PRD's ≈ thickness/3, and the coarsest value clearing OpenVDB's measured interior-signing floor (half-thickness ≥ 2×voxel_size); at `t/3` the interior can fail to sign negative at all, which would empty-mask the medial walk. That grid is reachable from a realized B-rep via `Engine::realize_solid_sdf_at`. The B-rep→Voxel path itself is unchanged and pre-existing: the two-stage `BRep --occt--> Mesh --openvdb--> Voxel` chain over the descriptor's `(Convert { from: Mesh }, Voxel)` entry. Two caveats carried forward, both filed: **(1)** the resolution is honoured by the post-build DIRECT recipe, NOT by the dispatcher's conversion executor, which still voxelizes at the honest floor because its intermediate realization-cache entry is `NO_OPTIONS`-keyed — making that stage options-carrying is the ESC-3433-117 aliasing hazard and needs its own cache-key work (task **#6989**). **(2)** the lowering to `SampledField` remains DENSE, bounded by a 256Mi-voxel budget checked in Rust before any FFI allocation; the ≈10⁷ sparse-active-voxel projection below (a 1 m part at 0.1 mm voxels) is four orders over that ceiling and is now REFUSED BY NAME rather than allocated for and mislabelled (task **#6988** retires the dense lowering; lifting the ceiling itself is **#8212**). The v0.4 shell-mesh-coarse working point is unaffected: the PRD's own 100 mm plate with a 1 mm feature implies ≈ 2.0M dense voxels, ≈ 130× under budget.
- **2026-05-13 (PRD `shell-extract-engine-bridge`):** The engine-integration half of the original decomposition — T18 (auto-classification dispatch), T19 (shell extraction failure handling), T20 (persistent-naming for derived mid-surface entities, engine-side fold-in), and T23 (end-to-end thin-walled-bracket example) — has been re-filed under `docs/prds/v0_4/shell-extract-engine-bridge.md` (cluster C-19 / GR-021 disposition). Dispositions: tasks 3031 (T18) and 3032 (T19) cancelled with `reopen_reason` pointing to the bridge PRD; task 3036 (T23) cancelled with `reopen_reason` pointing to bridge PRD task ι; task 3033 (T20) producer-side stands (`done`), engine-side fold-in re-filed as bridge PRD task ζ. Reason for re-filing: original T18–T20 prose pre-dated GR-001 / GR-002 / GR-016 landing; the bridge PRD's vertical slices replace those tasks under post-2026-05-12 seam ownership.
- **2026-05-12 (audit cluster C-20):** The v0.4 element-formulation contract is downgraded from MITC3+ to **bare MITC3 on flat-facet triangles**. Empirical and theoretical work under task 3349 established that the MITC3+ cubic-bubble enrichment is mathematically inert on flat-facet elements (`K_NB ≡ 0` by the divergence theorem for the standard `ξη(1−ξ−η)` bubble; shear-B-matrix routing reproduces bare-MITC3 results bit-identically). True MITC3+ requires a curved-element formulation with a position-dependent Jacobian; that work is filed as task **3392** (curved-element shell formulation, pending, future enhancement — not a v0.4 deliverable). The benchmark suite (task 3034) now ships with widened pass bands that reflect bare-MITC3 reality on curved-shell tests (pinched cylinder, Scordelis-Lo, hemisphere); the widened bands are the v0.4 contract, not a defect. Locking-class accuracy on curved shells returns when 3392 lands.

## Goal

Add 2D shell elements to Reify's structural-analysis stack so that thin bodies — flexures, sheet metal, panels, casings — solve accurately and cheaply. Tet-only FEA underperforms badly here; shells are the conventional answer in commercial CAD-FEA. The defining UX commitment for v0.4 shells: **the user does not annotate thin features**. Reify auto-detects, extracts the mid-surface, picks the right element formulation, and reports through-thickness stress correctly — including for bodies buried in libraries whose thinness depends on parameters resolved at evaluation time.

## Background

The v0.3 FEA PRD (`structural-analysis-fea.md`) ships P1/P2 tetrahedral elements only. This is fine for blocky bodies but breaks down for thin features:

- **Shear locking** — linear (P1) tets exhibit severe shear locking in bending, often underestimating thin-body deflection by 30–50%. P2 tets reduce locking substantially but don't eliminate it; even P2 underperforms shells by 2–5× on thin features.
- **Element-count explosion** — maintaining sane aspect ratio (<10:1) through a 1mm flexure in a 100mm part demands many tets across thickness, which cascades to many tets longitudinally. A single flexure can drive element counts to 50K–200K when the underlying physics needs ~500 DOFs.
- **Stress concentrations at flexure necks** — tet meshes need local refinement that nobody asks for explicitly.

The v0.3 PRD acknowledges this gap and adds a thin-body diagnostic warning that points at this PRD as the eventual fix.

Shell elements are mature in commercial FEA: Abaqus S3R, Ansys SHELL181, MFEM RT_TraceFiniteElement, etc. Reify's handwritten faer-rs solver path makes adding shells tractable — element kernel is the new work, the linear-algebra layer is reused.

## Why deferred to v0.4

- Needs **v0.3 linear-static FEA shipped** as foundation — shares solver kernel, BCs, materials, options. Building shells before tets is backwards.
- Needs **v0.2 OpenVDB voxel kernel** as foundation for voxel-medial mid-surface extraction (see Resolved design decisions). Building shells before the dispatcher exposes a voxel-realization path means hand-rolling either an OCCT offset path (brittle) or a separate voxelizer (duplication).
- **Mixed shell/tet auto-segmentation** is the dominant motivator for shells in a parameter-driven design language, and it requires the medial extractor to be field-quality, not just thin-sheet-quality. v0.4 timing lets the v0.2 OpenVDB integration mature on field-level use cases first.

## Sketch of approach

Five logically separable pieces:

1. **Voxel/medial mid-surface extraction.** Realize the body as `ReprKind::Voxel` via the v0.2 multi-kernel dispatcher (sparse narrow-band OpenVDB). Compute a medial-surface mask: voxels where two opposing nearest-surface points lie at approximately equal distance. Extract iso-surface of mask → triangle mid-surface mesh; per-vertex thickness = 2 × SDF at corresponding voxel (free byproduct).
2. **Per-region auto-classification.** Per body, the medial mask either (a) covers the whole body with consistent thickness/extent ratio → shell, (b) is empty / thickness/extent ratio too high → tet, (c) covers part of the body → mixed shell + tet. Classification determines the meshing and element-kernel route. No user annotation required for the common case.
3. **Shell element formulation.** Bare MITC3 Reissner-Mindlin triangle elements (3-node, 6 DOFs/node, mixed-interpolation strain to eliminate transverse-shear locking) on flat-facet triangles. P1 only for v0.4; P2 deferred unless demand surfaces. MITC3+ cubic-bubble enrichment for curved-element accuracy is filed as a future enhancement (task 3392) — see Updates above. Reuses isotropic constitutive law from v0.3.
4. **Shell/tet coupling.** MPC (multi-point constraint) tying at interfaces. Three tying points across thickness on the tet side; constrain shell rotational DOFs to displacement gradients on the tet side. Reuses the v0.3 row-elimination machinery built for Dirichlet BCs.
5. **Annotation surface for explicit overrides.** `@shell(thickness = ...)` to force shell treatment with optional thickness override (extracted otherwise); `@solid` to force tet treatment. Both validate against medial extraction and error when the geometry is incompatible.

User-visible result type: `ElasticResult.stress` becomes a structured field with `top`, `mid`, `bottom` channels for shell elements (tet elements use `mid` only with `top`/`bottom` set equal to `mid`). Stress tensors are reported in a local frame attached to each mid-surface element, with a `frame` field for transformation to global. GUI rendering of these additions is tracked in `fea-gui-rendering-shells.md`.

## Pre-conditions for activating

- v0.3 linear-static FEA shipped (kernel, BCs, materials, mesher, validation suite).
- v0.2 multi-kernel work has shipped the OpenVDB integration: `ReprKind::Voxel` realizable from B-rep via the dispatcher's conversion chain at resolutions sufficient for shell-mesh-coarse use (≈ thickness/4 voxel size for the thinnest expected feature; the admissible band is t/4 … t/6 — see the 2026-09-18 update).
- Topology selectors mature enough to express face-tagged thicknesses and to address mid-surface entities (composes with persistent-naming-v2's derived-geometry naming sub-vocabulary).
- Concrete user demand for thin-body FEA (flexures, sheet metal designs in active use).

## Resolved design decisions (2026-05-05)

**Mid-surface extraction: voxel/medial via OpenVDB.** Single approach, no tiered fallback. Comparison considered:

| Candidate                  | Robustness                | Thickness output             | Build cost                          | Mixed-region support |
|----------------------------|---------------------------|------------------------------|-------------------------------------|----------------------|
| OCCT `BRepOffsetAPI`       | Brittle on T-junctions, fillets, edges | Parametric (offset surface)  | Already available (v0.1 OCCT)       | No                   |
| Manifold mesh medial       | Reasonable                | Per-vertex from mesh distance | Available (v0.2 Manifold)           | Possible, awkward    |
| **OpenVDB voxel/medial**   | **Robust on arbitrary geometry, including topology change under params** | **Per-vertex from SDF (free)** | **Available (v0.2 OpenVDB)**        | **Falls out for free** |

Cost picture: OpenVDB sparse narrow-band only allocates voxels near the surface (~10⁷ active voxels for a 1m part with 0.1mm voxels and 0.1m² of thin-sheet surface — orders of magnitude smaller than dense or uniform-octree). Resolution defaults to thickness/4 for the thinnest expected feature; user-overridable via `ElasticOptions.shell_voxel_size`. That override is bounded on BOTH sides: coarser than t/4 is refused by name, and finer than t/6 is accepted but silently unmeasurable — the medial extractor's narrow band drops the mid-plane voxel and every measurement degrades to `NoMeasurement` with no diagnostic. See the 2026-09-18 update.

**Element formulation: bare MITC3 triangles on flat facets, P1 only, with a future MITC3+ curved-element enhancement (task 3392).** Reasons for the family choice over alternatives like DKT: (a) the MITC3 family's valid range (L/t > ~3) overlaps tet valid range (L/t < ~10) so there's no error-gap in the auto-classification dichotomy; (b) DKT's silent inaccuracy in the L/t = 5–20 marginal-thickness regime is a credibility-killing bug class, not worth the simpler kernel; (c) quad shells deferred because mid-surface quad meshing is uneven on curvy mid-surfaces and no v0.4 use case demands it. The v0.4 deliverable is bare MITC3 on flat-facet triangles: the MITC3+ cubic-bubble enrichment is mathematically inert for flat facets (see Updates above), so curved-shell locking returns on coarse meshes — pinched cylinder, Scordelis-Lo, and hemisphere tests under-predict published references by 21–2200× at the resolutions used in the validation suite. The fix path is curved-element MITC3+ with a position-dependent Jacobian, queued as task 3392; v0.4 ships honest bare-MITC3 with widened benchmark bands rather than a credibility-killing accuracy claim.

**Auto-classification by default. No annotation required for the common case.** The trichotomy (definitely-shell, definitely-tet, ambiguous error) collapses to a dichotomy via formulation-range overlap. Per-body procedure:

- Run voxel/medial extraction.
- If medial mask covers whole body with thickness/extent ratio < `shell_threshold` (default 0.2, equivalent to L/t > 5): shell.
- If medial mask is empty or thickness/extent ratio > `shell_threshold` everywhere: tet.
- Otherwise (mask covers part of the body): mixed shell + tet, auto-segmented per region.

The "ambiguous middle" error case essentially never fires in default operation. The single residual error case is "user explicitly `@shell`'d a body with too-high thickness/extent ratio anywhere," detected free during extraction and reported with diagnostic.

**Mixed shell/tet bodies are first-class, not a v0.4.x follow-on.** Auto-segmentation per region is the dominant motivator: a flexure attached to a solid block in a parameter-driven library is exactly the case the user cannot annotate manually. Per-region segmentation: medial mask connectivity → "shell-eligible regions" (where mask exists with consistent thickness/extent ratio) vs "tet regions" (where mask is absent or ratio too high). Each region meshes with the appropriate kernel, MPC tying at interfaces.

**MPC coupling at shell/tet junctions.** Three tying points across thickness on the tet side; shell rotational DOFs constrained to displacement gradients of tet displacement field. Implementation reuses the v0.3 row-elimination plumbing — same code path as Dirichlet BCs, no new linear-algebra surface.

**Stress through thickness: top/mid/bottom fields.** Bending stress (the dominant stress on flexures) lives on top and bottom surfaces, not the mid-surface. `ElasticResult.stress` extends to a structured field with `top`, `mid`, `bottom` channels. Tet results populate all three with the same value (no through-thickness variation to report); shell results populate them per the through-thickness integration. Backward-compatible: code that reads `result.stress` (now equivalent to `result.stress.mid`) continues to work for tet-dominated workloads.

**Stress frame: local (in-plane / out-of-plane), with frame field for global transformation.** Returning a global tensor would lose the membrane-vs-bending decomposition that makes shell results interpretable. The `frame` field on shell results gives per-element local-to-global rotation; stdlib helper `to_global(stress, frame)` available when global tensor is wanted.

**BC framework: rotation auto-clamp on `FixedSupport`, explicit `PinnedSupport` for opt-out.** A shell `FixedSupport` that doesn't clamp rotations is a "pin" not a "clamp" — the difference is a factor of 4× in tip deflection, and the silent-pin bug would mislead designers. Default: `FixedSupport` on a shell auto-clamps rotational DOFs. New `PinnedSupport` stdlib type for the explicit-pin case (free rotation, displacement-only constraint). Tet `FixedSupport` semantics unchanged.

**Failure semantics: hard error on explicit `@shell`, fallback-with-diagnostic on auto.** When extraction fails or yields too-thick geometry on a `@shell`-annotated body, it's a model error and the user wants to know now. When extraction fails on auto-classification, it's a hint that the body is genuinely solid; fall back to tet meshing with a diagnostic so the user can verify if surprising. Failure causes mapped to specific diagnostics (no medial mask, inconsistent thickness, too-thick anywhere, multi-thickness step exceeds threshold, etc.).

**Persistent-naming for derived mid-surfaces.** Mid-surface faces and edges are derived geometry; they need stable IDs so users can attach BCs, thicknesses, and probes that survive parameter changes. Composes with `persistent-naming-v2.md` — adds a derived-geometry naming sub-vocabulary for mid-surface entities (e.g., `body.mid_surface().face("region_0")`, `body.mid_surface().edge("flex_root")`).

**Validation: shell-specific benchmarks.** Pinched cylinder, Scordelis-Lo roof, hemisphere with point loads, twisted beam — the canonical shell formulation tests with known reference solutions and locking sensitivity. Plus a mixed shell/tet benchmark: flexure attached to a solid block (canonical coupling problem).

**GUI rendering deferred to sibling PRD.** Shell-specific rendering (mid-surface vs. extruded display, top/mid/bottom stress toggle, mixed shell/tet body rendering, shell-normal debug overlay) tracked separately in `fea-gui-rendering-shells.md`. Headless shell FEA is independently valuable; GUI lands in parallel.

## Open design questions

- **Medial-extraction edge-pruning threshold.** Spurious branches at body edges and corners need pruning by branch-length-vs-local-thickness ratio. Default ratio TBD empirically once the extractor is implemented; configurable via `ElasticOptions.shell_branch_prune_ratio`.
- **Voxel resolution auto-default.** `thickness/4` is the lean for the thinnest expected feature (measured; `thickness/3` was the original lean and is unreachable — see the 2026-09-18 update), but "thinnest expected feature" requires either user hint or a coarse-voxelization-and-iterate pre-pass. Decide during implementation.
- **`@shell(thickness=...)` argument required vs. optional.** Lean: optional — extraction provides thickness, the argument is a override / declaration of intent. Confirm during stdlib task.
- **Mid-surface remeshing threshold.** When the extracted triangle mesh has poor element quality (sliver triangles), invoke MMG2D-style remeshing or fail with diagnostic. Quality threshold TBD empirically.

## Decomposition plan

Twenty-three tasks. Voxel-medial extraction (T1-T4) and shell element kernel (T5-T9) are independent and parallelisable. Mixed-element work (T10-T12) and engine integration (T18-T20) gate on both. All tasks queued with `planning_mode = true` (architect plans before implementation).

**Supersession note (2026-05-13):** The engine-integration tasks T18, T19, T20 (engine-side fold-in), and T23 have been re-filed under `docs/prds/v0_4/shell-extract-engine-bridge.md` as the active source-of-truth for engine-side integration. Mappings: T18 → bridge task δ (task 3031 cancelled); T19 → bridge task ε (task 3032 cancelled); T23 → bridge task ι (task 3036 cancelled); T20 split — producer-side (populate mid-surface attribute records) done under task 3033, engine-side fold-in into `TopologyAttributeTable` re-filed as bridge task ζ. See §"Updates" above and the per-task annotations below.

**Voxel-medial mid-surface extraction (depends on v0.2 OpenVDB):**

1. `reify-shell-extract` crate skeleton + voxel-medial mask algorithm. Per-voxel bidirectional nearest-surface query via OpenVDB SDF, gradient-discontinuity detection, medial mask output as a sparse voxel grid. **Gate:** v0.2 OpenVDB Voxel ReprKind realizable from B-rep at thickness-relevant resolutions.
2. Mid-surface mesh extraction: iso-surface from medial mask (sparse-grid marching-cubes equivalent), per-vertex thickness from SDF. Output is a triangle mesh tagged with per-vertex thickness field.
3. Spurious-branch pruning: detect and remove medial-surface branches whose length/local-thickness ratio falls below `shell_branch_prune_ratio` (configurable, empirical default). Standard medial-axis-cleanup algorithm.
4. Per-region segmentation classifier: connected-component analysis on medial mask + thickness/extent ratio per component. Output: region labels per voxel, tagged mid-surface patches per region, per-region classification (shell-eligible / tet-eligible / mixed-component-of-body).

**Shell element kernel (independent of mid-surface extraction; can be developed in parallel):**

5. MITC3 element formulation in `reify-solver-elastic`: shape functions, tying-point evaluation, mixed-strain interpolation for transverse shear. Reference element in local 2D frame. Bare MITC3 on flat facets is the v0.4 contract; MITC3+ curved-element enhancement is the follow-up task 3392 (see Updates above).
6. Shell stiffness assembly under isotropic linear-elastic constitutive law: through-thickness analytical integration (constant-thickness, isotropic D matrix), local-to-global transformation per element using mid-surface frame.
7. Shell stress recovery: top/mid/bottom stress fields in local frame; per-element `frame` field for global-frame transformation. Sampling helpers for arbitrary mid-surface point queries.
8. Shell BC application: Dirichlet on rotational DOFs (auto-clamp from `FixedSupport`); explicit `PinnedSupport` opt-out path. Reuses v0.3 row-elimination plumbing.
9. Shell mid-surface mesher: triangulate mid-surface mesh from extractor output, quality checks (triangle aspect ratio, min angle), optional MMG2D-style remeshing on quality failure. Default Gmsh 2D from extractor mesh.

**Mixed shell/tet integration (depends on extraction T1-T4 and element kernel T5-T9):**

10. MPC tying mechanism: shell-rotation ↔ tet-displacement-gradient constraint equations, three tying points across thickness on tet side. Reuses v0.3 row-elimination machinery; one new constraint type alongside Dirichlet, no new linear-algebra surface.
11. Mixed-element global assembly: K matrix assembly handling tet + shell + tying constraints in one system. Per-element-kind sparse pattern, unified solve via existing CG solver.
12. Mixed-region body partitioning: take auto-segmenter output (T4), mesh tet regions with Gmsh (existing v0.3 path), mesh shell regions with mid-surface mesher (T9), wire MPCs at interfaces (T10).

**Stdlib / language surface (independent of solver gates; parallel-shippable):**

13. `@shell(thickness = ...)` annotation: parse, validate, optional thickness param. Compiler integration; thickness extracted from medial analysis if argument omitted.
14. `@solid` annotation: parse, validate, force-tet behavior — bypasses extraction entirely.
15. `PinnedSupport` stdlib type and shell-aware extension to `FixedSupport`: auto-clamp rotation when applied to a shell entity, explicit-pin via `PinnedSupport`. Type compatibility checks at call site.
16. `ElasticResult` extension for shell results: structured stress field with `top` / `mid` / `bottom` channels and per-element `frame` field. Tet results populate all channels with the same value (backward-compatible); existing `result.stress` access aliases to `result.stress.mid`.
17. `ElasticOptions` extension: `shell_threshold` (default 0.2 thickness/extent ratio), `shell_voxel_size` (default thickness/4 of thinnest feature, admissible band t/4 … t/6, with iterative auto-default fallback), `shell_branch_prune_ratio`, `shell_force` (off/auto/on, settable globally and per-body via annotation).

**Engine integration (depends on extraction + kernel + stdlib):**

18. Auto-classification dispatch: per-body, run voxel/medial extraction (cached as a ComputeNode keyed on geometry hash + extraction options); decide shell / tet / mixed per region; route to appropriate kernel path. Cache key includes extraction options so threshold changes invalidate cleanly. Superseded by `shell-extract-engine-bridge.md` task δ (task 3031 cancelled); the auto-classification dispatch now wires through a `shell-extract::extract` ComputeNode upstream of the FEA solve.
19. Shell extraction failure handling: hard-error on `@shell` annotated bodies, fallback-with-diagnostic on auto-classified bodies. Diagnostic mapping for common failures: no medial mask, inconsistent thickness, too-thick anywhere, multi-thickness step exceeds threshold, segmentation produced no clear regions. Superseded by `shell-extract-engine-bridge.md` task ε (task 3032 cancelled); the seven-diagnostic vocabulary and `@shell`-hard-error / auto-fallback policy live there.
20. Persistent-naming for derived mid-surface entities: stable IDs for mid-surface faces and edges. Adds a derived-geometry naming sub-vocabulary on top of `persistent-naming-v2`. **Gate:** persistent-naming-v2 PRD shipped or its derived-geometry hook landed. Producer-side landed under task 3033 (done); engine-side fold-in into `TopologyAttributeTable` re-filed as `shell-extract-engine-bridge.md` task ζ.

**Validation & polish:**

21. Shell benchmark suite: pinched cylinder, Scordelis-Lo roof, hemisphere with point loads, twisted beam. Reference solutions, locking-detection assertions, P1-MITC3 accuracy comparisons against published values. Pass bands on the three curved-shell tests are widened to bracket bare-MITC3 under-prediction (~21–2200× on coarse meshes); the widened bands are the v0.4 contract, not a defect — tightening to published MacNeal-Harder references gates on the curved-element MITC3+ enhancement (task 3392).
22. Mixed-region validation: flexure-on-block test case (canonical shell/tet coupling problem). Compares against published reference solution; verifies MPC tying gives smooth stress/displacement across the interface.
23. End-to-end example: thin-walled bracket with `param thickness : Length = auto`, `minimize mass subject to max(stress.top.von_mises) < material.yield_stress`. Demonstrates auto-classification + shell-element FEA + auto-resolve loop closing the design loop on a thin-body design. Superseded by `shell-extract-engine-bridge.md` task ι (task 3036 cancelled); the bridge PRD's ι ships a concrete-thickness end-to-end leaf, with the `param thickness = auto` auto-resolution variant deferred to the auto-resolution-backtracking PRD.

## Out of scope for this PRD

- Composite / laminated shells — `v0_5/composite-laminated-shells.md` stub.
- Varying-thickness shells (non-uniform thickness across mid-surface) — `v0_5/varying-thickness-shells.md` stub. Note: voxel-medial extraction *already* produces per-vertex thickness, but v0.4 collapses to per-body scalar; v0.5 preserves the field.
- Shell stability / buckling analysis — `v0_5/structural-stability-buckling.md` stub.
- Membrane-only or plate-only formulations — covered as degenerate cases of full shell.
- Beams / 1D structural elements — sibling PRD if demand emerges.
- P2 (6-node) shell elements — defer until P1 ships and demand surfaces.
- Quad shell elements (4-node MITC4 / S4R-style) — defer; mid-surface quad meshing is uneven and no v0.4 use case demands it.
- GUI rendering of shell results — `v0_4/fea-gui-rendering-shells.md` sibling PRD.

## Relationship to other PRDs and tasks

- **Successor to `structural-analysis-fea.md`** — addresses the thin-body limitation explicitly called out in v0.3. Shares solver kernel, materials, BC framework, options structure. The v0.3 thin-body diagnostic (warning only) becomes actionable here.
- **Hard dependency on `multi-kernel.md` (v0.2) — specifically OpenVDB Voxel ReprKind** for mid-surface extraction.
- **Hard dependency on `persistent-naming-v2.md`** for derived-geometry naming of mid-surface entities (T20).
- **Partial overlap with `hex-wedge-meshing.md`** — both address thin-body issues but via different routes (hex/wedge is anisotropic 3D solid mesh on swept geometry; this PRD is 2D shell on arbitrary thin geometry). Hex/wedge is smaller scope and ships v0.3.x; shells is the proper general fix.
- **Composes with `multi-load-case-fea.md`** — shells participate in multi-load workflows the same way solids do; envelope reductions work over the new structured stress field.
- **Composes with `mesh-morphing.md`** — mid-surface morphs alongside the original body geometry under parameter changes; warm-start preservation works the same way as for tet meshes.
- **Composes with `a-posteriori-error-estimation.md`** — Z-Z indicator extends to shell elements with through-thickness sampling; refinement strategy may differ (in-plane refinement vs. through-thickness, the latter often handled by formulation choice rather than refinement).
- **Sibling: `fea-gui-rendering-shells.md` (v0.4)** — GUI work for shell rendering, parallel-shippable.
- **Successor stubs: `composite-laminated-shells.md`, `varying-thickness-shells.md`, `structural-stability-buckling.md` (all v0.5+)** — domain extensions filed for when use cases emerge.
