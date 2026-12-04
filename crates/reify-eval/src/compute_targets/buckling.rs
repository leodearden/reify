//! Trampoline for `solver::buckling` — the `fn solve_buckling`
//! @optimized target (PRD §13 task ε, docs/prds/v0_5/buckling-eigensolver.md).
//!
//! # Contract (§13-ε)
//!
//! Receives the 7 `value_inputs` matching the fn signature:
//!   `(material, length, width, height, loads, supports, options)`
//!
//! Builds a column mesh (compression axis = longest dimension, pin-pin BCs),
//! calls `solve_buckling_kernel`, returns a `BucklingResult`-shaped
//! `Value::StructureInstance`.
//!
//! # Analytical reference
//!
//! For a pin-pin column: P_cr = π²·E·I / L²
//! The smoke test uses L=0.8m, cross-section 20×20mm, Steel AISI 1045
//! (E=205 GPa). The P1-tet mesh at nx=ny=8,nz=160 yields ~9.2% error.
//!
//! # Cache-hit contract (§3 + Final-gate)
//!
//! `solver::buckling` is on the `significance_filter::is_opted_in` allowlist,
//! so a re-dispatched result is compared under that filter's per-field policy
//! before it invalidates downstream cells. The generic Final-gate in
//! `engine_eval.rs` short-circuits re-dispatch when all inputs AND the output
//! VC are already `Freshness::Final` from a prior `Engine::eval()` call.
//!
//! # Field-population contract for `pre_stress` (task 4084/α)
//!
//! The `pre_stress` field of the returned `BucklingResult` is an `ElasticResult`-shaped
//! `StructureInstance` with the following fields populated:
//!
//! - **`displacement`** — `Value::Field{source:Sampled, domain:point3<Length>,
//!   codomain:vec3<Length>}` backed by `SampledField{kind:Regular3D}`.
//!   `data.len() == grid_count × 3`; row-major x-outer/z-inner, 3 displacement
//!   components (dx, dy, dz) contiguous per grid point.  Interior grid points of
//!   the column solid have finite values; `f64::NAN` is the out-of-solid sentinel.
//!
//! - **`stress`** — `Value::Field{source:Sampled, domain:point3<Length>,
//!   codomain:tensor(2,3,Pressure)}` backed by `SampledField{kind:Regular3D}`.
//!   `data.len() == grid_count × 9`; row-major x-outer/z-inner,
//!   components `σ_xx,σ_xy,σ_xz, σ_yx,σ_yy,σ_yz, σ_zx,σ_zy,σ_zz` per grid point.
//!   Out-of-solid points carry `f64::NAN × 9`.
//!
//! - **`frame`** — `Value::Undef` (tet/solid, global Cartesian frame).
//!
//! - **`max_von_mises`** — `Value::Scalar{PRESSURE}` (element-max, unchanged by α).
//!
//! ## Grid-resolution rule
//!
//! Grid counts = solve-mesh element counts `(nx, ny, nz)` where `nx=ny=8` and
//! `nz = round(lz / cross_elem_size)`.  Grid spans `[0,lx] × [0,ly] × [0,lz]`.
//! `spacing[i] = (max[i] - min[i]) / counts[i]`.  For a fixed geometry, two
//! `eval()` calls produce bit-identical grid metadata (`grids_equal` holds).
//!
//! ## Determinism
//!
//! Row-major index loops only; no `HashMap`, `Date`, or `random`.  The §8-η
//! Final-gate preserves `DISPATCH_COUNT==1` across successive `eval()` calls.
//!
//! # StructureTypeId sentinel
//!
//! The trampoline carries no `StructureRegistry` access. All StructureInstances
//! use `StructureTypeId(u32::MAX)` as a synthetic sentinel (same convention as
//! `elastic_static.rs`).
//!
//! # BucklingMode.mode_shape
//!
//! The mode_shape field is a `Value::Map { "displaced_positions": Value::List<Real> }`
//! of length 3·n_nodes (flat xyz = undeformed base + kernel eigenvector per node).
//! A companion top-level `base_node_positions: Value::List<Real>` carries the
//! undeformed node coordinates so the GUI animator can reconstruct any phase/scale
//! without extra data.  Populated by task ι/3458.
//!
//! # reference_load param for critical_load
//!
//! The kernel returns a dimensionless multiplier λ (λ × F_applied = P_cr).
//! F_applied is the sum of the `PointLoad` forces in `loads`
//! ([`reference_load`]); a load kind the buckling column does not honour, or
//! a zero total, is refused, never replaced by a stand-in load. The
//! `critical_load(result, reference_load)` helper in solver_buckling.ri
//! takes an explicit `reference_load: Force` param — see design decision DD-1
//! in .task/plan.json and the non-blocking escalate_info filed at task 3454.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use reify_core::{Diagnostic, DiagnosticCode, DimensionVector};
use reify_ir::{
    InterpolationKind, OpaqueState, PersistentMap, SampledField, SampledGridKind,
    StructureInstanceData, StructureTypeId, Value,
};
use reify_solver_elastic::{
    BucklingKernelOptions, DirichletBc, ElementOrder, GridSpec, IsotropicElastic, StressElement,
    apply_point_load, assembly::test_support::promote_tets_to_p2, recover_nodal_stress_p1,
    resample_multi_nodal_to_grid, solve_buckling_kernel, solve_buckling_kernel_p2, tet_volume_p1,
};

use super::stdlib_inputs::{
    BucklingMode, BucklingOptions, DecodeFailure, DecodeStdlibInput, DecodedLoads,
    InputDecodeError, LoadPath, LoadSpec, decode_loads, read_positional,
};
use crate::arg_acceptance::length_spec;
use crate::{CancellationHandle, ComputeOutcome, RealizationReadHandle};

/// Trampoline for `solver::buckling`.
///
/// Accepts the seven `value_inputs` corresponding to:
///
/// ```text
/// [0] material  : ElasticMaterial    (Value::StructureInstance)
/// [1] length    : Length             (Value::Scalar { dimension: LENGTH })
/// [2] width     : Length             (Value::Scalar { dimension: LENGTH })
/// [3] height    : Length             (Value::Scalar { dimension: LENGTH })
/// [4] loads     : List<…>            (Value::List; PointLoad forces are summed;
///                                     another kind, or a zero total, is refused)
/// [5] supports  : List<…>            (Value::List of FixedSupport StructureInstances)
/// [6] options   : BucklingOptions    (Value::StructureInstance)
/// ```
///
/// Returns a `BucklingResult`-shaped `Value::StructureInstance` with:
/// - `modes`: `Value::List` of `BucklingMode` StructureInstances
///   (`eigenvalue: Real(λ)`, `mode_shape: Undef`)
/// - `converged`: `Value::Bool`
/// - `iterations`: `Value::Int(0)` — intentionally unpopulated for task ε.
///   `BucklingKernelResult` does not expose an eigensolver iteration count;
///   the field is reserved for a future kernel extension (cf. elastic_static
///   which propagates the CG iteration count from its solver result).
/// - `pre_stress`: `ElasticResult`-shaped StructureInstance (Undef fields +
///   `max_von_mises: Scalar<Pressure>`, `converged: Bool(true)`, `iterations: Int(0)`)
pub fn solve_buckling_trampoline(
    value_inputs: &[Value],
    _realization_inputs: &[RealizationReadHandle],
    _options: &Value,
    _prior_warm_state: Option<&OpaqueState>,
    _cancellation: &CancellationHandle,
) -> ComputeOutcome {
    // ── (1)-(3) Material, geometry scalars (SI: metres), total PointLoad ─────
    let BucklingInputs {
        mat,
        length,
        width,
        height,
        total_load,
    } = match read_buckling_inputs(value_inputs) {
        Ok(inputs) => inputs,
        Err(err) => return err.into_failed("solve_buckling_trampoline"),
    };

    // ── (4) BucklingOptions ──────────────────────────────────────────────────
    let options = match BucklingOptions::decode(&value_inputs[6]) {
        Ok(options) => options,
        Err(err) => return err.into_failed("solve_buckling_trampoline"),
    };
    let element_order = options.element_order;

    // ── (4b) supports input — intentionally unused in task-ε slice ────────────
    //
    // value_inputs[5] carries the FixedSupport list from the caller, but BCs are
    // hardcoded to pin-pin (lateral clamp at both Z-end faces + one axial anchor)
    // to match the analytical k=1 Euler reference P_cr = π²EI/L².  Any column
    // geometry — fixed-free, fixed-fixed, etc. — silently receives pin-pin BCs
    // in this slice.  Support-driven BC selection is deferred (no live task)
    // (see elastic_static.rs "presence sufficient" note for the analogous pattern).
    let _ = &value_inputs[5];

    // ── (5) Build column mesh (compression axis = Z = longest dimension) ──────
    //
    // Geometry: column along Z axis, cross-section in XY plane.
    // lx = width (X), ly = height (Y), lz = length (Z = compression axis).
    //
    // Mesh density:
    //   P1: nx=ny=8 — mirrors euler_column_pin_pin.rs (nx=ny=8, nz=160 for the
    //       20×20×800 mm smoke column), giving the validated 9.2%-error result.
    //   P2: nx=ny=2 — coarsen cross-section to nx=2 per DD-3; P2 quadratic
    //       elements resolve bending curvature without fine discretization.
    //       The validated fixed_guided P2 fixture reaches 0.06% at nx=ny=2,nz=32
    //       (~2.2s release); the trampoline's nz≈40 is slightly finer.
    //
    // nz: derived from the same formula for both orders.
    //   cross_elem_size = min(lx,ly)/(nx/2): ~5 mm for P1 (nx=8), ~10 mm for P2 (nx=2).
    //   nz = round(lz / cross_elem_size).max(1).
    let (nx, ny): (usize, usize) = match element_order {
        ElementOrder::P1 => (8, 8),
        ElementOrder::P2 => (2, 2),
    };
    let lx = width;
    let ly = height;
    let lz = length;
    // nz: axial element size = min(lx,ly) / (nx/2).
    // For P1 (nx=8): divisor=4 → ~5 mm; for P2 (nx=2): divisor=1 → ~10 mm.
    // nx/2 is always ≥ 1 for both nx=8 and nx=2.
    let cross_elem_size = lx.min(ly) / (nx / 2) as f64;
    let nz: usize = ((lz / cross_elem_size).round() as usize).max(1);
    // Sanity: 20×20×800 mm: P1 → cross=0.005, nz=160 ✓; P2 → cross=0.01, nz=80.

    let nx1 = nx + 1;
    let ny1 = ny + 1;
    let nz1 = nz + 1;
    let n_nodes_p1 = nx1 * ny1 * nz1;

    // Node linearisation: (k, j, i) — matches euler_column_pin_pin.rs
    let node_id = |i: usize, j: usize, k: usize| -> usize { k * nx1 * ny1 + j * nx1 + i };
    let node_xyz = |i: usize, j: usize, k: usize| -> [f64; 3] {
        [
            i as f64 * lx / nx as f64,
            j as f64 * ly / ny as f64,
            k as f64 * lz / nz as f64,
        ]
    };

    let mut nodes = Vec::with_capacity(n_nodes_p1);
    for k in 0..nz1 {
        for j in 0..ny1 {
            for i in 0..nx1 {
                nodes.push(node_xyz(i, j, k));
            }
        }
    }

    // Six-tet long-diagonal brick decomposition (same as euler_column_pin_pin.rs)
    const TET_SPLITS: [[usize; 4]; 6] = [
        [0, 1, 2, 6],
        [0, 2, 3, 6],
        [0, 3, 7, 6],
        [0, 7, 4, 6],
        [0, 4, 5, 6],
        [0, 5, 1, 6],
    ];

    let mut tets: Vec<[usize; 4]> = Vec::with_capacity(nx * ny * nz * 6);
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let corner = [
                    node_id(i, j, k),
                    node_id(i + 1, j, k),
                    node_id(i + 1, j + 1, k),
                    node_id(i, j + 1, k),
                    node_id(i, j, k + 1),
                    node_id(i + 1, j, k + 1),
                    node_id(i + 1, j + 1, k + 1),
                    node_id(i, j + 1, k + 1),
                ];
                for split in TET_SPLITS {
                    tets.push([
                        corner[split[0]],
                        corner[split[1]],
                        corner[split[2]],
                        corner[split[3]],
                    ]);
                }
            }
        }
    }

    let opts = BucklingKernelOptions {
        n_modes: options.n_modes,
        eigen_tol: options.tol,
        eigen_max_iters: options.max_iters,
        cg_tolerance: 1e-10,
        cg_max_iter: 10_000,
    };

    // ── (6/7/8) BCs + load + kernel — branched on element_order ──────────────
    //
    // P1 branch: node_id-based BCs + load + solve_buckling_kernel (bit-identical
    //   to the pre-dispatch code path — zero regression on P1 results).
    //
    // P2 branch: promote P1 mesh to P2 via promote_tets_to_p2, then build
    //   coordinate-based BCs over nodes_p2 (catches corner + edge-midpoint nodes
    //   on end faces — DD-4), load on top-face corner nodes, call
    //   solve_buckling_kernel_p2. pre_stress resampling reuses the P1 corner
    //   mesh (DD-5): corners are the first n_p1 entries of nodes_p2.
    let kernel_result;
    let nodes_p2_storage: Vec<[f64; 3]>; // populated only in P2 branch; uninit in P1 path
    let active_nodes: &[[f64; 3]]; // borrows nodes (P1) or nodes_p2_storage (P2)

    match element_order {
        ElementOrder::P1 => {
            // ── P1: BCs via node_id (unchanged) ──────────────────────────────
            let mut bcs: Vec<DirichletBc> = Vec::new();
            for k_face in [0usize, nz] {
                for j in 0..=ny {
                    for i in 0..=nx {
                        let n = node_id(i, j, k_face);
                        bcs.push(DirichletBc {
                            dof: 3 * n,
                            value: 0.0,
                        }); // u_x
                        bcs.push(DirichletBc {
                            dof: 3 * n + 1,
                            value: 0.0,
                        }); // u_y
                    }
                }
            }
            let anchor = node_id(0, 0, 0);
            bcs.push(DirichletBc {
                dof: 3 * anchor + 2,
                value: 0.0,
            }); // u_z

            // ── P1: load — distribute across top-face nodes ───────────────────
            let n_top = (nx + 1) * (ny + 1);
            let mut f = vec![0.0f64; 3 * n_nodes_p1];
            for j in 0..=ny {
                for i in 0..=nx {
                    let n = node_id(i, j, nz);
                    apply_point_load(&mut f, n, [0.0, 0.0, -total_load / n_top as f64]);
                }
            }

            kernel_result = solve_buckling_kernel(&nodes, &tets, &mat, &bcs, &f, &[], opts);
            active_nodes = &nodes; // borrow directly — no clone needed (P1 active mesh == nodes)
        }

        ElementOrder::P2 => {
            // ── P2: promote P1 mesh to 10-node quadratic tets ────────────────
            let (promoted, tets_p2) = promote_tets_to_p2(&nodes, &tets);
            nodes_p2_storage = promoted; // move into outer-scope slot; active_nodes borrows it below
            let n_nodes_p2 = nodes_p2_storage.len();

            // ── P2: BCs by COORDINATE over nodes_p2_storage (catches corner +
            //   midpoints on both end faces — DD-4).
            let mut bcs: Vec<DirichletBc> = Vec::new();
            for (n, xyz) in nodes_p2_storage.iter().enumerate() {
                let z = xyz[2];
                if (z).abs() < 1e-10 || (z - lz).abs() < 1e-10 {
                    // Node is on z=0 or z=lz face: lateral clamp (pin-pin).
                    bcs.push(DirichletBc {
                        dof: 3 * n,
                        value: 0.0,
                    }); // u_x
                    bcs.push(DirichletBc {
                        dof: 3 * n + 1,
                        value: 0.0,
                    }); // u_y
                }
            }
            // Axial anchor at node 0 (= P1 corner (0,0,0), preserved in P2 mesh).
            bcs.push(DirichletBc { dof: 2, value: 0.0 }); // u_z at node 0

            // ── P2: load on top-face CORNER nodes (via node_id over nx=2 grid) ─
            // These are P1 indices (first n_p1 entries of nodes_p2_storage), still
            // valid in the promoted mesh.  Loading corners only matches the validated
            // fixed_guided P2 fixture; the eigenvalue normalises by total load.
            let n_top = (nx + 1) * (ny + 1);
            let mut f = vec![0.0f64; 3 * n_nodes_p2];
            for j in 0..=ny {
                for i in 0..=nx {
                    let n = node_id(i, j, nz);
                    apply_point_load(&mut f, n, [0.0, 0.0, -total_load / n_top as f64]);
                }
            }

            kernel_result =
                solve_buckling_kernel_p2(&nodes_p2_storage, &tets_p2, &mat, &bcs, &f, &[], opts);
            active_nodes = &nodes_p2_storage;
        }
    }

    // ── (9) Compute max_von_mises from pre_stress_per_element ─────────────────
    //
    // Von Mises: σ_VM = sqrt(½·[(σ_xx−σ_yy)²+(σ_yy−σ_zz)²+(σ_zz−σ_xx)²
    //                          + 6·(σ_xy²+σ_yz²+σ_zx²)])
    let max_von_mises = kernel_result
        .pre_stress_per_element
        .iter()
        .map(|sigma| {
            let sxx = sigma[0][0];
            let syy = sigma[1][1];
            let szz = sigma[2][2];
            let sxy = sigma[0][1];
            let syz = sigma[1][2];
            let szx = sigma[0][2];
            f64::sqrt(
                0.5 * ((sxx - syy).powi(2)
                    + (syy - szz).powi(2)
                    + (szz - sxx).powi(2)
                    + 6.0 * (sxy * sxy + syz * syz + szx * szx)),
            )
        })
        .fold(0.0f64, f64::max);

    // ── (10a) Resample pre_stress displacement + stress onto Regular3D grid ─────
    //
    // For P1: resampling uses (nodes, tets) — unchanged.
    // For P2 (DD-5): reuse the P1 corner mesh (nodes, tets) with corner-subset
    //   displacement pre_stress_displacement[..3*n_p1]. Corners are the first
    //   n_p1 entries of nodes_p2 (promote_tets_to_p2 preserves corner indices).
    //   Per-element stress count == n_tets (promotion keeps tet count).
    //
    // Grid counts = solve-mesh element counts (nx × ny × nz), bounds = body bounds.
    let pre_stress_grid = GridSpec {
        bounds_min: [0.0, 0.0, 0.0],
        bounds_max: [lx, ly, lz],
        counts: [nx, ny, nz],
    };

    // Corner-subset displacement: for P1 this is the full array; for P2 we take
    // the first 3*n_p1 entries (the corner-node displacements).
    let n_corner_nodes = n_nodes_p1;
    let ps_disp_corner = &kernel_result.pre_stress_displacement[..3 * n_corner_nodes];

    // Recover nodal stress from per-element tensors (volume-weighted average).
    // Uses the P1 corner (nodes, tets) for both P1 and P2 (DD-5).
    let ps_stress_elements: Vec<StressElement> = tets
        .iter()
        .enumerate()
        .map(|(e, tet)| {
            let phys4 = [nodes[tet[0]], nodes[tet[1]], nodes[tet[2]], nodes[tet[3]]];
            StressElement {
                connectivity: tet.as_slice(),
                stress: kernel_result.pre_stress_per_element[e],
                volume: tet_volume_p1(&phys4),
            }
        })
        .collect();
    let ps_nodal_stress = recover_nodal_stress_p1(n_corner_nodes, &ps_stress_elements);

    // Flatten nodal stress [[f64;3];3] → stride-9 row-major.
    // Layout: σ_xx,σ_xy,σ_xz, σ_yx,σ_yy,σ_yz, σ_zx,σ_zy,σ_zz per node.
    let ps_nodal_stress_flat = super::flatten_nodal_stress(&ps_nodal_stress);

    // Single geometry pass: locate the containing tet once per grid point,
    // then interpolate both displacement (stride 3) and stress (stride 9).
    // This halves the O(grid·elems) point-location cost vs. two separate calls —
    // important for buckling (~13k grid points × 61k tets).
    let mut sampled = resample_multi_nodal_to_grid(
        &nodes,
        &tets,
        &[
            (ps_disp_corner, 3, "displacement"),
            (&ps_nodal_stress_flat, 9, "stress"),
        ],
        &pre_stress_grid,
        1e-9,
    );
    debug_assert_eq!(
        sampled.len(),
        2,
        "expected 2 sampled fields (displacement + stress)"
    );
    let ps_stress_sf = sampled.pop().unwrap(); // index 1
    let ps_disp_sf = sampled.pop().unwrap(); // index 0

    let ps_disp_field = super::sampled_disp_field(ps_disp_sf);
    let ps_stress_field = super::sampled_stress_field(ps_stress_sf);

    // ── (10) Build pre_stress ElasticResult StructureInstance ─────────────────
    let pre_stress_fields: PersistentMap<String, Value> = [
        ("displacement".to_string(), ps_disp_field),
        ("stress".to_string(), ps_stress_field),
        ("frame".to_string(), Value::Undef),
        (
            "max_von_mises".to_string(),
            Value::Scalar {
                si_value: max_von_mises,
                dimension: DimensionVector::PRESSURE,
            },
        ),
        ("converged".to_string(), Value::Bool(true)),
        ("iterations".to_string(), Value::Int(0)),
    ]
    .into_iter()
    .collect();

    let pre_stress = Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "ElasticResult".to_string(),
        version: 1,
        fields: pre_stress_fields,
    }));

    // ── (11) Build modes list ─────────────────────────────────────────────────
    //
    // Modes are already sorted ascending |λ| by the kernel.
    // mode_shape: Value::Map { "displaced_positions": flat xyz list } (task ι/3458).
    // Displaced positions = undeformed base node positions + mode-shape eigenvector.
    //
    // For P1: kernel.BucklingMode.mode_shape has length 3·n_p1; active_nodes == nodes (P1 corners).
    // For P2: kernel.BucklingMode.mode_shape has length 3·n_p2; active_nodes == nodes_p2 (all P2 nodes).
    // In both cases the debug_assert checks mode_shape.len() == 3·active_nodes.len().
    let modes_list: Vec<Value> = kernel_result
        .modes
        .iter()
        .map(|m| {
            // Flat displaced-position list: [x0+dx0, y0+dy0, z0+dz0, x1+dx1, ...].
            // active_nodes[i] = [xi, yi, zi]; m.mode_shape[3i..3i+3] = [dxi, dyi, dzi].
            //
            // Guard: the kernel contract requires mode_shape.len() == 3·n_active_nodes.
            // chunks_exact+zip silently truncates when lengths diverge, so we assert
            // loudly in tests/debug rather than producing a silent too-short list.
            debug_assert_eq!(
                m.mode_shape.len(),
                3 * active_nodes.len(),
                "mode_shape length {} != 3·n_active_nodes {} — kernel contract violated",
                m.mode_shape.len(),
                3 * active_nodes.len(),
            );
            let displaced: Vec<Value> = active_nodes
                .iter()
                .zip(m.mode_shape.chunks_exact(3))
                .flat_map(|(base, disp)| {
                    [
                        Value::Real(base[0] + disp[0]),
                        Value::Real(base[1] + disp[1]),
                        Value::Real(base[2] + disp[2]),
                    ]
                })
                .collect();
            let mode_shape_map: BTreeMap<Value, Value> = [(
                Value::String("displaced_positions".to_string()),
                Value::List(displaced),
            )]
            .into_iter()
            .collect();
            let mode_fields: PersistentMap<String, Value> = [
                ("eigenvalue".to_string(), Value::Real(m.eigenvalue)),
                ("mode_shape".to_string(), Value::Map(mode_shape_map)),
            ]
            .into_iter()
            .collect();
            Value::StructureInstance(Box::new(StructureInstanceData {
                type_id: StructureTypeId(u32::MAX),
                type_name: "BucklingMode".to_string(),
                version: 1,
                fields: mode_fields,
            }))
        })
        .collect();

    // ── (12) Build BucklingResult StructureInstance ───────────────────────────
    //
    // base_node_positions: flat xyz list of the undeformed node positions used
    // in the active mesh (P1: n_p1 nodes; P2: n_p2 nodes including midpoints).
    // The GUI animator uses this as the phase=0 reference frame and reconstructs
    // displaced positions via pos(phase, scale) = base + phase·scale·(peak − base).
    let base_node_positions: Vec<Value> = active_nodes
        .iter()
        .flat_map(|xyz| {
            [
                Value::Real(xyz[0]),
                Value::Real(xyz[1]),
                Value::Real(xyz[2]),
            ]
        })
        .collect();

    let result_fields: PersistentMap<String, Value> = [
        ("modes".to_string(), Value::List(modes_list)),
        (
            "converged".to_string(),
            Value::Bool(kernel_result.converged),
        ),
        // iterations: BucklingKernelResult carries no eigensolver iteration count;
        // this field is intentionally unpopulated for task ε (see trampoline doc).
        ("iterations".to_string(), Value::Int(0)),
        ("pre_stress".to_string(), pre_stress),
        (
            "base_node_positions".to_string(),
            Value::List(base_node_positions),
        ),
    ]
    .into_iter()
    .collect();

    let result = Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "BucklingResult".to_string(),
        version: 1,
        fields: result_fields,
    }));

    // ── (13) Return ComputeOutcome::Completed ────────────────────────────────
    let diagnostics = buckling_unsupported_option_diagnostics(&options);
    ComputeOutcome::Completed {
        result,
        new_warm_state: None,
        cost_per_byte: None,
        diagnostics,
        structured_detail: vec![],
    }
}

// ── helpers ───────────────────────────────────────────────────────────────────

/// Emit a `W_BucklingOptionUnsupported` Warning for each declared-but-unhonored
/// `BucklingOptions` param whose value differs from its declared default; the
/// solve continues with the kernel's own strategy (advisory Warning only).
///
/// The three params and the default each is compared with:
///   - `mode`       — `"shift_invert"`; `"dense"` and `"lanczos_no_shift"` warn.
///   - `sigma`      — `0.0`; any non-zero value warns.
///   - `auto_dense` — `true`; `false` warns.
///
/// Firing on any non-default value, even a declared one such as
/// `mode: "dense"`, is honest because the kernel honors none of them.
/// The comparands restate the `.ri` defaults; #7079 C3 replaces them with the
/// ctor-evaluated declared default, and #7179 / #7263 honor the params.
fn buckling_unsupported_option_diagnostics(options: &BucklingOptions) -> Vec<Diagnostic> {
    /// Central template so the three call sites cannot drift apart. `path` is
    /// the param's `BucklingOptions.<param>` path.
    fn unsupported_diag(
        path: &str,
        value_str: &str,
        kernel_note: &str,
        default_str: &str,
    ) -> Diagnostic {
        Diagnostic::warning(format!(
            "{path} = {value_str} is declared but not yet honored by \
             the solver::buckling trampoline ({kernel_note}); solve falls back to the \
             default {default_str}",
        ))
        .with_code(DiagnosticCode::BucklingOptionUnsupported)
    }

    let mut diags = Vec::new();

    if options.mode != BucklingMode::ShiftInvert {
        diags.push(unsupported_diag(
            "BucklingOptions.mode",
            &format!("{:?}", options.mode.spelling()),
            "the buckling kernel has no mode-select input yet",
            &format!("{:?}", BucklingMode::ShiftInvert.spelling()),
        ));
    }

    if options.sigma != 0.0 {
        diags.push(unsupported_diag(
            "BucklingOptions.sigma",
            &options.sigma.to_string(),
            "the buckling kernel has no shift-origin input yet",
            "0.0",
        ));
    }

    if !options.auto_dense {
        diags.push(unsupported_diag(
            "BucklingOptions.auto_dense",
            "false",
            "the buckling kernel has no dense-fallback toggle yet",
            "true",
        ));
    }

    diags
}

/// The validated scalar inputs of [`solve_buckling_trampoline`].
struct BucklingInputs {
    mat: IsotropicElastic,
    length: f64,
    width: f64,
    height: f64,
    total_load: f64,
}

/// Read material → length → width → height → loads through the same
/// readers as `solve_elastic_static`, returning the first `Err`.
fn read_buckling_inputs(value_inputs: &[Value]) -> Result<BucklingInputs, InputDecodeError> {
    Ok(BucklingInputs {
        mat: IsotropicElastic::decode(&value_inputs[0])?,
        length: read_positional(&value_inputs[1], "length", &length_spec())?,
        width: read_positional(&value_inputs[2], "width", &length_spec())?,
        height: read_positional(&value_inputs[3], "height", &length_spec())?,
        total_load: reference_load(&value_inputs[4])?,
    })
}

/// The load λ scales: the sum of the `PointLoad` forces the `loads` list
/// decodes to on the buckling column, which refuses every other kind. A zero
/// total has no meaningful λ, so it is refused, unless a load was omitted as
/// unresolved: that load may yet make the total non-zero, so the zero is
/// `Unresolved`, the quiet failure of decision 2.
fn reference_load(val: &Value) -> Result<f64, InputDecodeError> {
    let DecodedLoads { loads, omitted } = decode_loads(val, LoadPath::BucklingColumn)?;
    let total: f64 = loads
        .iter()
        .map(|load| match load {
            LoadSpec::Point(point) => point.force,
            LoadSpec::Pressure(_) | LoadSpec::Gravity(_) => unreachable!(
                "the BucklingColumn row of stdlib_inputs::loads::honoured_kind refuses \
                 PressureLoad and Gravity; a row that honours one must apply it here"
            ),
        })
        .sum();
    if total != 0.0 {
        return Ok(total);
    }
    Err(if omitted > 0 {
        InputDecodeError::new("loads", None, DecodeFailure::Unresolved)
    } else {
        InputDecodeError::wrong_shape(
            "loads",
            None,
            "a non-zero total PointLoad force",
            "0 N".to_string(),
        )
    })
}

// ── Persistent-cache value bridge (task #3459 step-4) ────────────────────────

/// Extract a [`crate::persistent_cache::BucklingResultCache`] from a
/// `BucklingResult`-shaped `Value::StructureInstance`.
///
/// Returns `None` if `v` is not a `BucklingResult` StructureInstance, or if
/// any required field is missing or has an unexpected shape.
///
/// # Extraction rules
///
/// | Cache field        | Value field path                                        |
/// |--------------------|--------------------------------------------------------|
/// | eigenvalues        | modes[*].eigenvalue (Real)                             |
/// | mode_shapes (flat) | modes[*].mode_shape["displaced_positions"] (List<Real>)|
/// | base_node_positions| base_node_positions (List<Real>)                       |
/// | converged          | converged (Bool)                                       |
/// | iterations         | iterations (Int cast to u32)                           |
/// | ps_* fields        | pre_stress via elastic_result_from_value               |
/// | solve_time_ms      | 0 (not stored in Value; intentionally left 0, consistent with elastic) |
///
/// `solve_time_ms` is intentionally set to 0 — the trampoline's solve cost is
/// not stored in the result Value and no call site populates it at write time.
/// This is consistent with the `elastic_result_from_value` precedent and means
/// buckling entries are treated as zero-cost by cost-weighted LRU eviction.
pub(crate) fn buckling_result_from_value(
    v: &Value,
) -> Option<crate::persistent_cache::BucklingResultCache> {
    let data = match v {
        Value::StructureInstance(d) if d.type_name == "BucklingResult" => d,
        _ => return None,
    };
    let fields = &data.fields;

    let converged = match fields.get("converged") {
        Some(Value::Bool(b)) => *b,
        _ => false,
    };

    let iterations: u32 = match fields.get("iterations") {
        Some(Value::Int(n)) => (*n).try_into().unwrap_or(0_u32),
        _ => 0_u32,
    };

    let base_node_positions: Vec<f64> = match fields.get("base_node_positions") {
        Some(Value::List(items)) => {
            // Strict: any non-Real element signals a malformed Value — propagate
            // None rather than silently dropping elements and producing a
            // shorter-than-expected slab that would mis-stride reconstruction.
            let mut result = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Real(r) => result.push(*r),
                    _ => return None,
                }
            }
            result
        }
        _ => Vec::new(),
    };

    let modes_val = match fields.get("modes") {
        Some(Value::List(items)) => items,
        _ => return None,
    };

    let mut eigenvalues: Vec<f64> = Vec::with_capacity(modes_val.len());
    let mut mode_shapes_flat: Vec<f64> = Vec::new();

    for mode in modes_val {
        let mode_data = match mode {
            Value::StructureInstance(d) if d.type_name == "BucklingMode" => d,
            _ => return None,
        };
        let eigenvalue = match mode_data.fields.get("eigenvalue") {
            Some(Value::Real(r)) => *r,
            _ => return None,
        };
        eigenvalues.push(eigenvalue);

        let displaced: Vec<f64> = match mode_data.fields.get("mode_shape") {
            Some(Value::Map(m)) => {
                match m.get(&Value::String("displaced_positions".to_string())) {
                    Some(Value::List(items)) => {
                        // Strict: any non-Real element signals a malformed Value
                        // — propagate None rather than silently dropping elements
                        // and producing a shorter slab that mis-strides later.
                        let mut result = Vec::with_capacity(items.len());
                        for item in items {
                            match item {
                                Value::Real(r) => result.push(*r),
                                _ => return None,
                            }
                        }
                        result
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        mode_shapes_flat.extend_from_slice(&displaced);
    }

    // Extract pre_stress via the elastic_result_from_value path (type_name=ElasticResult).
    // That function tolerates missing fields → empty/None; we propagate None only if the
    // pre_stress field itself is absent or not an ElasticResult StructureInstance.
    let pre_stress_val = fields.get("pre_stress").unwrap_or(&Value::Undef);
    let er = super::elastic_static::elastic_result_from_value(pre_stress_val)?;

    Some(crate::persistent_cache::BucklingResultCache {
        eigenvalues,
        mode_shapes: mode_shapes_flat,
        base_node_positions,
        converged,
        iterations,
        ps_displacement: er.displacement,
        ps_stress: er.stress,
        ps_max_von_mises: er.max_von_mises,
        ps_converged: er.converged,
        ps_iterations: er.iterations,
        ps_grid_bounds_min: er.grid_bounds_min,
        ps_grid_bounds_max: er.grid_bounds_max,
        ps_grid_counts: er.grid_counts,
        solve_time_ms: 0,
    })
}

/// Reconstruct a `BucklingResult`-typed `Value::StructureInstance` from a
/// persistent-cache [`crate::persistent_cache::BucklingResultCache`].
///
/// This is the inverse of [`buckling_result_from_value`]: the produced `Value`
/// must have the **same `content_hash()`** as the original trampoline output
/// (hash-identity contract).
///
/// # Critical invariants
///
/// - `pre_stress` is reconstructed with **exactly 6 fields**
///   (`displacement`, `stress`, `frame`, `max_von_mises`, `converged`, `iterations`)
///   to match the trampoline's `pre_stress_fields` construction — NOT the 10-field
///   layout of `value_from_elastic_result`, which would change the field count and
///   break hash-identity.
/// - Mode order is preserved (modes are stored/read in order, index-aligned with
///   `eigenvalues`).
/// - Empty data vecs produce `Value::Undef` for displacement/stress, matching the
///   trampoline on degenerate inputs.
pub(crate) fn value_from_buckling_result(
    cache: &crate::persistent_cache::BucklingResultCache,
) -> Value {
    use reify_ir::sampled::linspace_inclusive;

    // Rebuild axis grid for one axis given bounds and element-count.
    // Matches the formula in `resample_multi_nodal_to_grid_instrumented` exactly
    // (same as value_from_elastic_result) so SampledField metadata is bit-identical.
    let rebuild_axis = |bmin: f64, bmax: f64, n: u64| -> (f64, Vec<f64>) {
        let spacing = (bmax - bmin) / n.max(1) as f64;
        let grid = linspace_inclusive(bmin, bmax, spacing).unwrap_or_else(|_| vec![bmin]);
        (spacing, grid)
    };

    // Build a Regular3D SampledField from grid + data. Returns None when data is
    // empty so the caller emits Value::Undef (trampoline-consistent).
    let build_sf = |data: Vec<f64>, name: &str| -> Option<SampledField> {
        if data.is_empty() {
            return None;
        }
        let [nx, ny, nz] = cache.ps_grid_counts;
        let (sx, ax) = rebuild_axis(cache.ps_grid_bounds_min[0], cache.ps_grid_bounds_max[0], nx);
        let (sy, ay) = rebuild_axis(cache.ps_grid_bounds_min[1], cache.ps_grid_bounds_max[1], ny);
        let (sz, az) = rebuild_axis(cache.ps_grid_bounds_min[2], cache.ps_grid_bounds_max[2], nz);
        Some(SampledField {
            name: name.to_string(),
            kind: SampledGridKind::Regular3D,
            bounds_min: cache.ps_grid_bounds_min.to_vec(),
            bounds_max: cache.ps_grid_bounds_max.to_vec(),
            spacing: vec![sx, sy, sz],
            axis_grids: vec![ax, ay, az],
            interpolation: InterpolationKind::Linear,
            data,
            oob_emitted: AtomicBool::new(false),
        })
    };

    let disp_field = match build_sf(cache.ps_displacement.clone(), "displacement") {
        Some(sf) => super::sampled_disp_field(sf),
        None => Value::Undef,
    };
    let stress_field = match build_sf(cache.ps_stress.clone(), "stress") {
        Some(sf) => super::sampled_stress_field(sf),
        None => Value::Undef,
    };

    // pre_stress: EXACTLY 6 fields matching the trampoline's construction.
    // Using value_from_elastic_result (10 fields) would change field-count and
    // break content_hash identity — see design decision D2 in the task plan.
    let pre_stress_fields: PersistentMap<String, Value> = [
        ("displacement".to_string(), disp_field),
        ("stress".to_string(), stress_field),
        ("frame".to_string(), Value::Undef),
        (
            "max_von_mises".to_string(),
            Value::Scalar {
                si_value: cache.ps_max_von_mises,
                dimension: DimensionVector::PRESSURE,
            },
        ),
        ("converged".to_string(), Value::Bool(cache.ps_converged)),
        ("iterations".to_string(), Value::Int(cache.ps_iterations as i64)),
    ]
    .into_iter()
    .collect();

    let pre_stress = Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "ElasticResult".to_string(),
        version: 1,
        fields: pre_stress_fields,
    }));

    // Rebuild modes list. Stride = base_node_positions.len() = 3·n_active_nodes.
    let n_modes = cache.eigenvalues.len();
    let stride = cache.mode_shapes.len().checked_div(n_modes).unwrap_or(0);

    let modes_list: Vec<Value> = (0..n_modes)
        .map(|i| {
            let displaced_slice = &cache.mode_shapes[i * stride..(i + 1) * stride];
            let displaced: Vec<Value> =
                displaced_slice.iter().map(|&r| Value::Real(r)).collect();

            let mode_shape_map: BTreeMap<Value, Value> = [(
                Value::String("displaced_positions".to_string()),
                Value::List(displaced),
            )]
            .into_iter()
            .collect();

            let mode_fields: PersistentMap<String, Value> = [
                ("eigenvalue".to_string(), Value::Real(cache.eigenvalues[i])),
                ("mode_shape".to_string(), Value::Map(mode_shape_map)),
            ]
            .into_iter()
            .collect();

            Value::StructureInstance(Box::new(StructureInstanceData {
                type_id: StructureTypeId(u32::MAX),
                type_name: "BucklingMode".to_string(),
                version: 1,
                fields: mode_fields,
            }))
        })
        .collect();

    // base_node_positions: List<Real>
    let base_node_positions: Vec<Value> =
        cache.base_node_positions.iter().map(|&r| Value::Real(r)).collect();

    // BucklingResult: EXACTLY 5 fields (modes, converged, iterations, pre_stress,
    // base_node_positions) — the trampoline's result_fields layout.
    let result_fields: PersistentMap<String, Value> = [
        ("modes".to_string(), Value::List(modes_list)),
        ("converged".to_string(), Value::Bool(cache.converged)),
        ("iterations".to_string(), Value::Int(cache.iterations as i64)),
        ("pre_stress".to_string(), pre_stress),
        ("base_node_positions".to_string(), Value::List(base_node_positions)),
    ]
    .into_iter()
    .collect();

    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "BucklingResult".to_string(),
        version: 1,
        fields: result_fields,
    }))
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::AtomicBool;

    use reify_core::DimensionVector;
    use reify_ir::{
        InterpolationKind, PersistentMap, SampledField, SampledGridKind, StructureInstanceData,
        StructureTypeId, Value,
    };

    // ── step-3 RED (task #3459): value-bridge hash-identity ──────────────────
    //
    // Fails to compile until step-4 adds `buckling_result_from_value` and
    // `value_from_buckling_result` to this module.

    /// Build a small Regular3D SampledField for displacement (stride 3).
    ///
    /// Grid: 1×1×1 (counts=[1,1,1]) → 2 nodes per axis → 8 nodes total.
    /// Spacing = 1.0. Data = [0.1; 24] (8 nodes × 3 components).
    fn make_test_disp_sf() -> SampledField {
        SampledField {
            name: "displacement".to_string(),
            kind: SampledGridKind::Regular3D,
            bounds_min: vec![0.0, 0.0, 0.0],
            bounds_max: vec![1.0, 1.0, 1.0],
            spacing: vec![1.0, 1.0, 1.0],
            axis_grids: vec![vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]],
            interpolation: InterpolationKind::Linear,
            data: vec![0.1_f64; 24], // 8 nodes × 3
            oob_emitted: AtomicBool::new(false),
        }
    }

    /// Build a small Regular3D SampledField for stress (stride 9).
    ///
    /// Same grid as `make_test_disp_sf`; data = [0.2; 72] (8 nodes × 9 components).
    fn make_test_stress_sf() -> SampledField {
        SampledField {
            name: "stress".to_string(),
            kind: SampledGridKind::Regular3D,
            bounds_min: vec![0.0, 0.0, 0.0],
            bounds_max: vec![1.0, 1.0, 1.0],
            spacing: vec![1.0, 1.0, 1.0],
            axis_grids: vec![vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]],
            interpolation: InterpolationKind::Linear,
            data: vec![0.2_f64; 72], // 8 nodes × 9
            oob_emitted: AtomicBool::new(false),
        }
    }

    /// Construct a minimal `BucklingResult`-shaped `Value::StructureInstance`
    /// matching the exact layout emitted by `solve_buckling_trampoline`:
    /// - 2 modes, each with 2 active nodes (6 Real displaced positions)
    /// - 6-field `pre_stress` (displacement + stress as Regular3D Sampled,
    ///   frame = Undef, max_von_mises, converged, iterations)
    /// - `base_node_positions`: 6 Reals (2 nodes × xyz)
    fn make_minimal_buckling_result() -> Value {
        // Pre-stress fields (6 fields — trampoline layout).
        let disp_sf = make_test_disp_sf();
        let stress_sf = make_test_stress_sf();
        let ps_disp_field = crate::compute_targets::sampled_disp_field(disp_sf);
        let ps_stress_field = crate::compute_targets::sampled_stress_field(stress_sf);

        let pre_stress_fields: PersistentMap<String, Value> = [
            ("displacement".to_string(), ps_disp_field),
            ("stress".to_string(), ps_stress_field),
            ("frame".to_string(), Value::Undef),
            (
                "max_von_mises".to_string(),
                Value::Scalar {
                    si_value: 42.0_f64,
                    dimension: DimensionVector::PRESSURE,
                },
            ),
            ("converged".to_string(), Value::Bool(true)),
            ("iterations".to_string(), Value::Int(0_i64)),
        ]
        .into_iter()
        .collect();

        let pre_stress = Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: "ElasticResult".to_string(),
            version: 1,
            fields: pre_stress_fields,
        }));

        // Mode 0: eigenvalue 1.5, 2 active nodes → 6 displaced positions.
        let displaced0: Vec<Value> = [0.1_f64, 0.2, 0.3, 1.1, 0.4, 0.5]
            .iter()
            .map(|&r| Value::Real(r))
            .collect();
        let map0: BTreeMap<Value, Value> = [(
            Value::String("displaced_positions".to_string()),
            Value::List(displaced0),
        )]
        .into_iter()
        .collect();
        let mode_fields0: PersistentMap<String, Value> = [
            ("eigenvalue".to_string(), Value::Real(1.5_f64)),
            ("mode_shape".to_string(), Value::Map(map0)),
        ]
        .into_iter()
        .collect();
        let mode0 = Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: "BucklingMode".to_string(),
            version: 1,
            fields: mode_fields0,
        }));

        // Mode 1: eigenvalue 3.0.
        let displaced1: Vec<Value> = [0.6_f64, 0.7, 0.8, 1.6, 0.9, 1.0]
            .iter()
            .map(|&r| Value::Real(r))
            .collect();
        let map1: BTreeMap<Value, Value> = [(
            Value::String("displaced_positions".to_string()),
            Value::List(displaced1),
        )]
        .into_iter()
        .collect();
        let mode_fields1: PersistentMap<String, Value> = [
            ("eigenvalue".to_string(), Value::Real(3.0_f64)),
            ("mode_shape".to_string(), Value::Map(map1)),
        ]
        .into_iter()
        .collect();
        let mode1 = Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: "BucklingMode".to_string(),
            version: 1,
            fields: mode_fields1,
        }));

        // base_node_positions: flat xyz for 2 nodes.
        let base_node_positions: Vec<Value> = [0.0_f64, 0.0, 0.0, 1.0, 0.0, 0.0]
            .iter()
            .map(|&r| Value::Real(r))
            .collect();

        // 5-field BucklingResult.
        let result_fields: PersistentMap<String, Value> = [
            ("modes".to_string(), Value::List(vec![mode0, mode1])),
            ("converged".to_string(), Value::Bool(true)),
            ("iterations".to_string(), Value::Int(0_i64)),
            ("pre_stress".to_string(), pre_stress),
            ("base_node_positions".to_string(), Value::List(base_node_positions)),
        ]
        .into_iter()
        .collect();

        Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: "BucklingResult".to_string(),
            version: 1,
            fields: result_fields,
        }))
    }

    /// (step-3 RED / step-4 GREEN): value-bridge round-trip preserves content_hash.
    ///
    /// Verifies the hash-identity contract:
    /// `value_from_buckling_result(&buckling_result_from_value(v).unwrap()).content_hash() == v.content_hash()`
    ///
    /// RED until step-4 defines `buckling_result_from_value` and `value_from_buckling_result`.
    #[test]
    fn buckling_value_bridge_hash_identity() {
        let original = make_minimal_buckling_result();
        let orig_hash = original.content_hash();

        let cache = super::buckling_result_from_value(&original).expect(
            "buckling_result_from_value must return Some for a valid BucklingResult",
        );

        let reconstructed = super::value_from_buckling_result(&cache);
        let recon_hash = reconstructed.content_hash();

        assert_eq!(
            orig_hash,
            recon_hash,
            "value_from_buckling_result must produce hash-identical content\n\
             original hash:     {:?}\n\
             reconstructed hash: {:?}",
            orig_hash,
            recon_hash,
        );
    }

    /// (amend: suggestion 2) Hash-identity with a non-trivial Regular3D grid
    /// (counts=[2,2,2], spacing=0.5) to catch any formula drift between
    /// `rebuild_axis` in `value_from_buckling_result` and the real resampler.
    ///
    /// The SampledField metadata is computed via the **same** `linspace_inclusive`
    /// + spacing formula as `resample_multi_nodal_to_grid_instrumented` so that a
    ///   divergence in `rebuild_axis` would cause a content_hash mismatch here.
    ///
    /// The trivial-grid test (`buckling_value_bridge_hash_identity`) uses
    /// counts=[1,1,1] / spacing=1.0, where the integer-division formula is
    /// exact.  This test uses counts=[2,2,2] / spacing=0.5 to exercise the
    /// non-trivial code path and confirm that `linspace_inclusive` produces
    /// bit-identical output in both the SampledField constructor and the
    /// `rebuild_axis` closure.
    #[test]
    fn buckling_value_bridge_hash_identity_nontrivial_grid() {
        use reify_ir::sampled::linspace_inclusive;

        // Grid: 2×2×2 element-intervals → 3 nodes per axis → 27 nodes total.
        let bmin = [0.0_f64, 0.0, 0.0];
        let bmax = [1.0_f64, 1.0, 1.0];
        let counts = [2_u64, 2, 2];
        let n_nodes = 3_usize * 3 * 3; // 27

        // Compute spacing and axis_grids using the same formula as both
        // `resample_multi_nodal_to_grid` and `rebuild_axis` (value_from_buckling_result).
        // A drift between those two paths would cause the hash-identity check below to fail.
        let make_axis = |b0: f64, b1: f64, n: u64| -> (f64, Vec<f64>) {
            let spacing = (b1 - b0) / n.max(1) as f64;
            let grid = linspace_inclusive(b0, b1, spacing).unwrap_or_else(|_| vec![b0]);
            (spacing, grid)
        };
        let (sx, ax) = make_axis(bmin[0], bmax[0], counts[0]);
        let (sy, ay) = make_axis(bmin[1], bmax[1], counts[1]);
        let (sz, az) = make_axis(bmin[2], bmax[2], counts[2]);

        let disp_sf = SampledField {
            name: "displacement".to_string(),
            kind: SampledGridKind::Regular3D,
            bounds_min: bmin.to_vec(),
            bounds_max: bmax.to_vec(),
            spacing: vec![sx, sy, sz],
            axis_grids: vec![ax.clone(), ay.clone(), az.clone()],
            interpolation: InterpolationKind::Linear,
            data: vec![0.1_f64; n_nodes * 3], // 81 f64s
            oob_emitted: AtomicBool::new(false),
        };
        let stress_sf = SampledField {
            name: "stress".to_string(),
            kind: SampledGridKind::Regular3D,
            bounds_min: bmin.to_vec(),
            bounds_max: bmax.to_vec(),
            spacing: vec![sx, sy, sz],
            axis_grids: vec![ax, ay, az],
            interpolation: InterpolationKind::Linear,
            data: vec![0.2_f64; n_nodes * 9], // 243 f64s
            oob_emitted: AtomicBool::new(false),
        };

        let ps_disp_field = crate::compute_targets::sampled_disp_field(disp_sf);
        let ps_stress_field = crate::compute_targets::sampled_stress_field(stress_sf);

        let pre_stress_fields: PersistentMap<String, Value> = [
            ("displacement".to_string(), ps_disp_field),
            ("stress".to_string(), ps_stress_field),
            ("frame".to_string(), Value::Undef),
            (
                "max_von_mises".to_string(),
                Value::Scalar {
                    si_value: 100.0_f64,
                    dimension: DimensionVector::PRESSURE,
                },
            ),
            ("converged".to_string(), Value::Bool(true)),
            ("iterations".to_string(), Value::Int(5_i64)),
        ]
        .into_iter()
        .collect();
        let pre_stress = Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: "ElasticResult".to_string(),
            version: 1,
            fields: pre_stress_fields,
        }));

        // One mode, 4 active nodes → stride = 12.
        let stride = 4_usize * 3;
        let displaced: Vec<Value> =
            (0..stride).map(|i| Value::Real(i as f64 * 0.1)).collect();
        let mode_shape_map: std::collections::BTreeMap<Value, Value> = [(
            Value::String("displaced_positions".to_string()),
            Value::List(displaced),
        )]
        .into_iter()
        .collect();
        let mode_fields: PersistentMap<String, Value> = [
            ("eigenvalue".to_string(), Value::Real(2.5_f64)),
            ("mode_shape".to_string(), Value::Map(mode_shape_map)),
        ]
        .into_iter()
        .collect();
        let mode = Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: "BucklingMode".to_string(),
            version: 1,
            fields: mode_fields,
        }));

        let base_node_positions: Vec<Value> =
            (0..stride).map(|i| Value::Real(i as f64 * 0.05)).collect();

        let result_fields: PersistentMap<String, Value> = [
            ("modes".to_string(), Value::List(vec![mode])),
            ("converged".to_string(), Value::Bool(true)),
            ("iterations".to_string(), Value::Int(3_i64)),
            ("pre_stress".to_string(), pre_stress),
            (
                "base_node_positions".to_string(),
                Value::List(base_node_positions),
            ),
        ]
        .into_iter()
        .collect();
        let original = Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: "BucklingResult".to_string(),
            version: 1,
            fields: result_fields,
        }));

        let orig_hash = original.content_hash();
        let cache = super::buckling_result_from_value(&original).expect(
            "buckling_result_from_value must return Some for nontrivial BucklingResult",
        );
        assert_eq!(
            cache.ps_grid_counts, counts,
            "ps_grid_counts must be extracted correctly from the non-trivial grid"
        );
        let reconstructed = super::value_from_buckling_result(&cache);
        assert_eq!(
            reconstructed.content_hash(),
            orig_hash,
            "value_from_buckling_result must produce hash-identical content for \
             a non-trivial grid (spacing=0.5); rebuild_axis may have drifted from \
             the resampler formula"
        );
    }

    // ── task 6922 γ1: loads read through stdlib_inputs::loads; malformed inputs fail

    use crate::arg_acceptance::FieldRejection;
    use crate::compute_targets::stdlib_inputs::test_support::{
        down, gravity_load, named_target, normal_pressure_direction, pressure_load,
    };
    use crate::compute_targets::stdlib_inputs::{DecodeFailure, InputDecodeError};
    use crate::compute_targets::{scalar, structure};
    use crate::{CancellationHandle, ComputeOutcome};

    /// A `PointLoad` of `force` along −Z.
    fn point_load(force: Value) -> Value {
        crate::compute_targets::stdlib_inputs::test_support::point_load(force, down())
    }

    #[test]
    fn reference_load_sums_point_load_forces() {
        let loads = Value::List(vec![
            point_load(scalar(600.0, DimensionVector::FORCE)),
            point_load(scalar(400.0, DimensionVector::FORCE)),
        ]);
        assert_eq!(super::reference_load(&loads), Ok(1000.0));
    }

    /// `solve_buckling_trampoline` on `buckling_inputs` with `loads` at [4]
    /// and declared-default options at [6], so any failure is the loads'.
    fn buckling_outcome(loads: Vec<Value>) -> ComputeOutcome {
        let mut inputs = buckling_inputs();
        inputs[4] = Value::List(loads);
        inputs[6] = reify_test_support::stdlib_defaults::stdlib_default_instance("BucklingOptions");
        super::solve_buckling_trampoline(
            &inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        )
    }

    /// Buckling does not honour a PressureLoad or a Gravity load yet, so it
    /// refuses each, alone or beside a PointLoad it does honour, naming the
    /// live owner, never summing it as zero force.
    #[test]
    fn buckling_refuses_a_load_kind_it_cannot_honour_naming_its_owner() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        use crate::compute_targets::stdlib_inputs::{HonourOwner, LoadPath, decode_loads};
        let refused = [
            (
                "Gravity",
                gravity_load(scalar(9.8, DimensionVector::ACCELERATION), down()),
            ),
            (
                "PressureLoad",
                pressure_load(
                    scalar(5.0e6, DimensionVector::PRESSURE),
                    named_target("x_max"),
                    normal_pressure_direction(),
                ),
            ),
        ];
        for (kind, load) in refused {
            let alone = vec![load.clone()];
            let beside_a_point_load =
                vec![point_load(scalar(1000.0, DimensionVector::FORCE)), load];
            for loads in [alone, beside_a_point_load] {
                let decoded = decode_loads(&Value::List(loads.clone()), LoadPath::BucklingColumn);
                assert!(
                    matches!(
                        &decoded,
                        Err(InputDecodeError {
                            failure: DecodeFailure::UnsupportedKind {
                                owner: Some(HonourOwner { task: 7081, .. }),
                                ..
                            },
                            ..
                        })
                    ),
                    "{kind} must be refused naming #7081, got {decoded:?}"
                );
                let outcome = buckling_outcome(loads);
                let diagnostic = assert_one_coded_error(
                    &outcome,
                    reify_core::DiagnosticCode::FeaLoadKindUnsupported,
                    kind,
                );
                assert!(
                    diagnostic.message.contains("#7081"),
                    "{kind}: the message cites the owner: {:?}",
                    diagnostic.message
                );
            }
        }
    }

    /// λ scales the applied load, so a zero reference load has no meaningful
    /// λ: an empty `loads` list, or a zero total, is refused rather than
    /// solved against a phantom load.
    #[test]
    fn buckling_refuses_a_zero_reference_load() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        for loads in [
            vec![],
            vec![point_load(scalar(0.0, DimensionVector::FORCE))],
        ] {
            assert_one_coded_error(
                &buckling_outcome(loads),
                reify_core::DiagnosticCode::ComputeInputMalformed,
                "loads",
            );
        }
    }

    /// Decision 2: an unresolved load is omitted quietly, and when the loads
    /// that did resolve sum to zero (none at all, or a zero beside it) the
    /// solve fails with no diagnostic rather than erroring on a transient.
    #[test]
    fn buckling_with_an_unresolved_load_and_a_zero_total_fails_quietly() {
        for loads in [
            vec![point_load(Value::Undef)],
            vec![
                point_load(Value::Undef),
                point_load(scalar(0.0, DimensionVector::FORCE)),
            ],
        ] {
            crate::compute_targets::stdlib_inputs::test_support::assert_quiet_failure(
                &buckling_outcome(loads),
            );
        }
    }

    /// S15 γ (task 8683): no solver supports a `TractionLoad`, so buckling
    /// refuses it with a code instead of solving without it.
    #[test]
    fn buckling_fails_a_traction_load_as_an_unsupported_kind() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        let mut inputs = buckling_inputs();
        inputs[4] = Value::List(vec![
            point_load(scalar(1000.0, DimensionVector::FORCE)),
            structure(
                "TractionLoad",
                vec![
                    ("face", named_target("x_max")),
                    ("traction", scalar(1.0e3, DimensionVector::PRESSURE)),
                ],
            ),
        ]);
        let outcome = super::solve_buckling_trampoline(
            &inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let diagnostic = assert_one_coded_error(
            &outcome,
            reify_core::DiagnosticCode::FeaLoadKindUnsupported,
            "TractionLoad",
        );
        assert!(
            diagnostic.message.contains("#5800"),
            "the message cites the owner: {:?}",
            diagnostic.message
        );
    }

    #[test]
    fn reference_load_rejects_a_non_list_and_a_wrong_dimension_force() {
        let non_list = super::reference_load(&Value::Real(1.0));
        assert!(
            matches!(
                non_list,
                Err(InputDecodeError {
                    input: "loads",
                    failure: DecodeFailure::WrongShape { .. },
                    ..
                })
            ),
            "a non-List loads value must be a WrongShape at loads, got {non_list:?}"
        );
        let length_force = point_load(scalar(2.0, DimensionVector::LENGTH));
        let wrong = super::reference_load(&Value::List(vec![length_force]));
        assert!(
            matches!(
                &wrong,
                Err(InputDecodeError {
                    failure: DecodeFailure::Rejected(FieldRejection { path, rejection }),
                    ..
                }) if path == "PointLoad.force" && rejection.expected == "Force"
            ),
            "a LENGTH force must be Err(Rejected) naming PointLoad.force, got {wrong:?}"
        );
    }

    fn buckling_inputs() -> Vec<Value> {
        let len = |m: f64| scalar(m, DimensionVector::LENGTH);
        vec![
            structure(
                "Steel_AISI_1045",
                vec![
                    ("youngs_modulus", scalar(205.0e9, DimensionVector::PRESSURE)),
                    ("poisson_ratio", Value::Real(0.29)),
                ],
            ),
            len(0.8),
            len(0.02),
            len(0.02),
            Value::List(vec![point_load(scalar(1000.0, DimensionVector::FORCE))]),
            Value::List(vec![]),
            Value::Undef,
        ]
    }

    /// S15 α T1/T2 (task 8674): the material decodes as an `ElasticMaterial`,
    /// so a hand-built conformer missing a field or carrying a LENGTH modulus
    /// fails with ONE coded Error naming the trait path.
    #[test]
    fn solve_buckling_trampoline_fails_a_malformed_elastic_material_naming_the_trait_path() {
        use crate::compute_targets::stdlib_inputs::test_support::{
            assert_one_coded_error, material_missing_poisson_ratio,
            material_with_length_youngs_modulus,
        };
        use reify_core::DiagnosticCode;
        for (material, code, path) in [
            (
                material_missing_poisson_ratio(),
                DiagnosticCode::ComputeInputMalformed,
                "ElasticMaterial.poisson_ratio",
            ),
            (
                material_with_length_youngs_modulus(),
                DiagnosticCode::DimensionedArgRejected,
                "ElasticMaterial.youngs_modulus",
            ),
        ] {
            let mut inputs = buckling_inputs();
            inputs[0] = material;
            let outcome = super::solve_buckling_trampoline(
                &inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            assert_one_coded_error(&outcome, code, path);
        }
    }

    #[test]
    fn solve_buckling_trampoline_fails_malformed_inputs_instead_of_panicking() {
        let mut no_poisson = buckling_inputs();
        no_poisson[0] = structure(
            "Steel_AISI_1045",
            vec![("youngs_modulus", scalar(205.0e9, DimensionVector::PRESSURE))],
        );
        let mut cases = vec![(no_poisson, "ElasticMaterial.poisson_ratio")];
        for (index, malformed, arg) in [
            (4, Value::Real(1.0), "loads"),
            (0, Value::Real(0.0), "ElasticMaterial"),
            (1, Value::Real(1.0), "length"),
        ] {
            let mut inputs = buckling_inputs();
            inputs[index] = malformed;
            cases.push((inputs, arg));
        }

        for (inputs, arg) in cases {
            let outcome = super::solve_buckling_trampoline(
                &inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Failed { diagnostics, .. } = &outcome else {
                unreachable!("a malformed {arg} must yield Failed, got {outcome:?}");
            };
            let prefix = format!("solve_buckling_trampoline: {arg}:");
            assert!(
                diagnostics.iter().any(|d| {
                    d.severity == reify_core::Severity::Error
                        && d.code == Some(reify_core::DiagnosticCode::ComputeInputMalformed)
                        && d.message.starts_with(&prefix)
                }),
                "a malformed {arg} must yield a ComputeInputMalformed Error starting \
                 {prefix:?}, got {diagnostics:?}"
            );
        }
    }

    /// A column size of another dimension is refused, never read as metres.
    #[test]
    fn solve_buckling_trampoline_rejects_a_wrong_dimension_column_size() {
        for (index, arg) in [(1, "length"), (2, "width"), (3, "height")] {
            let mut inputs = buckling_inputs();
            inputs[index] = scalar(0.8, DimensionVector::MASS);
            let outcome = super::solve_buckling_trampoline(
                &inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Failed { diagnostics, .. } = &outcome else {
                unreachable!("a MASS {arg} must yield Failed, got {outcome:?}");
            };
            let prefix = format!("solve_buckling_trampoline: {arg} argument expects Length");
            assert!(
                diagnostics.iter().any(|d| {
                    d.severity == reify_core::Severity::Error
                        && d.code == Some(reify_core::DiagnosticCode::DimensionedArgRejected)
                        && d.message.starts_with(&prefix)
                }),
                "a MASS {arg} must yield a DimensionedArgRejected Error starting \
                 {prefix:?} and expecting a Length, got {diagnostics:?}"
            );
        }
    }
}
