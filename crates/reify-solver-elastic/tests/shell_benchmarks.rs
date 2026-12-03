// `node * 6 + axis` is the dominant DOF-index idiom in this file; allowing
// `+ 0` and `1 *` keeps the formula structure visible at every call site.
#![allow(clippy::identity_op)]

//! Integration tests for the shell FEA pipeline (PRD v0.4 task #21).
//!
//! # Scope: mostly smoke tests, with a few reference-anchored bands
//!
//! This file exercises the end-to-end shell assembly pipeline
//! (`shell_element_stiffness` → `assemble_global_stiffness` →
//! `apply_dirichlet_row_elimination` → dense-LU solve) on four canonical
//! shell-formulation geometries: the pinched cylinder, Scordelis-Lo roof,
//! hemisphere-with-point-loads, and twisted cantilever beam.
//!
//! These geometries are **drawn from** MacNeal & Harder (1985). Apart from the
//! reference-anchored tests listed below and the regression pins documented at
//! their own tests, the tests are **smoke tests**, not validated benchmarks:
//! their tip-displacement assertions check only:
//!   - **sign** (response is in the loaded direction),
//!   - **finiteness** (not NaN, not infinite),
//!   - **order of magnitude** (within a wide physically-plausible band).
//!
//! The pinched-cylinder, Scordelis-Lo and hemisphere smoke tests do **not**
//! assert against the published MacNeal-Harder reference values: bare MITC3 on
//! that curved geometry under-predicts at the 4×4 coarse mesh, reading 0.71 /
//! 0.14 / 0.05 of the reference on the roof / pinched cylinder / hemisphere.
//! Flat MITC3+ reads 0.74 / 0.28 / 0.68 there, and the curved
//! degenerate+ANS+bubble stack (0.76 / 0.27 / 0.39) is never meaningfully closer:
//! within 0.03 on the roof, farther on the pinched cylinder and the hemisphere.
//!
//! The reference-anchored tests are:
//!   - `scordelis_lo_roof_degenerate_stack_4x4_within_bathe_lee_2014_band`,
//!   - `hemisphere_flat_mitc3_plus_8x8_lands_within_the_macneal_harder_band`,
//!   - the twisted-beam ±10% band (below),
//!   - `curved_stack_is_never_meaningfully_more_accurate_than_flat_mitc3_plus_on_curved_benchmarks`,
//!     a tripwire on the measured evidence behind the shells PRD's routing
//!     decision (curved bodies route to flat MITC3+).
//!
//! The pinched-cylinder octant carries an in-plane rigid diaphragm and a mirror
//! on every z=0 node; the hemisphere quadrant carries P/2 at both of its load
//! points. The full measured table and the decision are in the 2026-12 §Updates
//! bullet of the shells PRD.
//!
//! The **twisted cantilever** additionally carries an absolute band:
//! `twisted_beam_flat_shell_tip_deflection_within_10_percent_of_reference`
//! holds bare MITC3 and the flat-facet MITC3+ element
//! (`shell_element_stiffness_mitc3_plus`) each within ±10% of the
//! MacNeal-Harder reference. The cubic bubble is inert in transverse shear on a
//! flat facet (K_NB^shear ≡ 0; see the `shell_assembly.rs` header) and becomes
//! live only on the curved director substrate of task 4065.
//!
//! In addition to the four geometry smoke tests, this file contains:
//!   - a **locking-detection** test verifying that MITC3 does not collapse
//!     under decreasing thickness (signature of shear-locking),
//!   - a flat-plate cantilever sanity test exercising the same end-to-end
//!     pipeline on a non-curved patch.
//!
//! # Drilling rotation (no test-local workaround)
//!
//! MITC3 carries zero stiffness along the local drilling rotation (θ_z,
//! rotation about the element normal). On the four curved benchmarks the
//! symmetry-plane Dirichlet BCs already pin enough θ_z DOFs that the
//! drilling kernel is fully constrained, so each test calls
//! `shell_element_stiffness` directly — no Hughes-Brezzi penalty helper
//! is interposed and the production assembly path is exercised
//! end-to-end. The flat-plate sanity test additionally pins θ_z=0 at its
//! free nodes (its elements all share a single normal, so the kernel
//! survives without that pin). The twisted beam is the measured exception on
//! refinement: with only its root clamp, both flat kernels drift upward (about
//! 1.27× the reference at 24×4 and 2.07× at 48×8) and the degenerate family
//! goes singular at 48×8 — recorded in the PRD bullet as a suspected drilling
//! sensitivity.
//! Review escalation: `esc-3034-165`.
//!
//! # PRD reference
//!
//! `docs/prds/v0_4/structural-analysis-shells.md`, task #21
//! ("Validation & polish").

use reify_solver_elastic::{
    AssemblyElement, AssemblyMode, DirichletBc, ElementStiffness, IsotropicElastic,
    apply_dirichlet_row_elimination, assemble_global_stiffness, shell_element_stiffness,
    shell_element_stiffness_degenerate, shell_element_stiffness_degenerate_ans,
    shell_element_stiffness_degenerate_ans_bubble, shell_element_stiffness_mitc3_plus,
};

// ─── test-local helpers ──────────────────────────────────────────────────────

/// Assemble, apply Dirichlet BCs, and solve a pure-shell FEA system via
/// dense LU factorization.
///
/// # Arguments
///
/// * `elements` — assembled shell elements (each with connectivity and K_e)
/// * `n_nodes` — total number of nodes; K_global is `(6·n_nodes)²`
/// * `dirichlet_bcs` — prescribed DOF values (row-elimination method)
/// * `point_loads_per_dof` — `(dof_index, force_value)` pairs accumulated
///   into the RHS vector
///
/// # Returns
///
/// Dense displacement vector `u` of length `6·n_nodes`: for node `n`, the
/// six entries `u[6n .. 6n+6]` are `[u_x, u_y, u_z, θ_x, θ_y, θ_z]`.
///
/// # Solve method
///
/// Dense LU via `faer`: replicates the pattern established in the existing
/// `dirichlet_bc_elimination_satisfies_original_equilibrium_at_free_dofs`
/// test (`crates/reify-solver-elastic/src/boundary/dirichlet.rs:696-732`).
/// Dense LU is adequate for coarse-mesh benchmarks (≤ ~300 DOFs).
fn solve_shell_system(
    elements: &[AssemblyElement<'_>],
    n_nodes: usize,
    dirichlet_bcs: &[DirichletBc],
    point_loads_per_dof: &[(usize, f64)],
) -> Vec<f64> {
    use faer::linalg::solvers::Solve;

    let ndof = 6 * n_nodes;

    // Assemble global stiffness matrix (pure-shell: D = 6 DOFs/node).
    let mut k = assemble_global_stiffness(n_nodes, elements, AssemblyMode::Deterministic);

    // Build load vector by accumulating point loads.
    let mut f = vec![0.0_f64; ndof];
    for &(dof, value) in point_loads_per_dof {
        f[dof] += value;
    }

    // Deduplicate BCs: apply_dirichlet_row_elimination panics on duplicate DOF
    // indices in debug builds. Corner nodes that lie on multiple symmetry planes
    // may appear in more than one BC group; we sort and dedup, keeping the first
    // occurrence. All our symmetry BCs are homogeneous (value=0.0), so collapsing
    // identical entries is safe — but a future test that prescribes a non-zero
    // displacement at a corner that also lands on a homogeneous symmetry plane
    // would have one of its values silently dropped here. Debug-assert that any
    // duplicate DOFs share the same value so the footgun surfaces in test runs.
    let mut bcs: Vec<DirichletBc> = dirichlet_bcs.to_vec();
    bcs.sort_by_key(|bc| bc.dof);
    if cfg!(debug_assertions) {
        for window in bcs.windows(2) {
            if window[0].dof == window[1].dof {
                assert_eq!(
                    window[0].value, window[1].value,
                    "duplicate Dirichlet BC at DOF {} with conflicting values \
                     ({} vs {}); solve_shell_system would silently drop one of them. \
                     Supply a single combined entry instead.",
                    window[0].dof, window[0].value, window[1].value,
                );
            }
        }
    }
    bcs.dedup_by_key(|bc| bc.dof);

    // Apply Dirichlet BCs via symmetric row elimination.
    apply_dirichlet_row_elimination(&mut k, &mut f, &bcs);

    // Dense LU solve: K · u = f.
    // Follows the pattern in dirichlet.rs:729-733.
    let k_dense = k.to_dense();
    let plu = k_dense.partial_piv_lu();
    let mut rhs = faer::Mat::<f64>::from_fn(ndof, 1, |i, _| f[i]);
    plu.solve_in_place(&mut rhs);

    rhs.col_as_slice(0_usize).to_vec()
}

/// Compute per-element shell stiffness matrices for every triangle in
/// `connectivity`.
///
/// # Arguments
///
/// * `nodes` — node coordinates (`nodes[k]` is the 3-D position of node `k`)
/// * `connectivity` — element node indices (`connectivity[e]` is `[n0, n1, n2]`)
/// * `thickness` — shell thickness (uniform across all elements)
/// * `mat` — isotropic elastic material properties
///
/// # Returns
///
/// `Vec<ElementStiffness>` with one entry per element, in the same order as
/// `connectivity`. Each entry is the 18×18 element stiffness matrix in the
/// element's local 6-DOF-per-node ordering.
fn build_shell_stiffnesses(
    nodes: &[[f64; 3]],
    connectivity: &[[usize; 3]],
    thickness: f64,
    mat: &IsotropicElastic,
) -> Vec<ElementStiffness> {
    connectivity
        .iter()
        .map(|conn| {
            let elem_nodes = [nodes[conn[0]], nodes[conn[1]], nodes[conn[2]]];
            shell_element_stiffness(&elem_nodes, thickness, mat)
        })
        .collect()
}

/// MITC3+ counterpart of [`build_shell_stiffnesses`]: builds one per-element
/// stiffness matrix per triangle via the genuine flat-facet MITC3+ element
/// [`shell_element_stiffness_mitc3_plus`] (Lee, Lee & Bathe 2014). Used to run
/// benchmarks with both flat formulations on the identical mesh / BCs / loads.
fn build_shell_stiffnesses_mitc3_plus(
    nodes: &[[f64; 3]],
    connectivity: &[[usize; 3]],
    thickness: f64,
    mat: &IsotropicElastic,
) -> Vec<ElementStiffness> {
    connectivity
        .iter()
        .map(|conn| {
            let elem_nodes = [nodes[conn[0]], nodes[conn[1]], nodes[conn[2]]];
            shell_element_stiffness_mitc3_plus(&elem_nodes, thickness, mat)
        })
        .collect()
}

/// Degenerate-shell counterpart of [`build_shell_stiffnesses_mitc3_plus`]: one
/// per-element stiffness via the curved-substrate element
/// [`shell_element_stiffness_degenerate`] (task 4068), fed per-node directors.
///
/// `directors[k]` is the unit through-thickness director (vertex normal) at
/// global node `k`; each element reads the three directors of its nodes. Used
/// to run a bending-dominated curved benchmark with both the flat MITC3+ and the
/// degenerate substrate on the identical mesh / BCs / loads.
fn build_shell_stiffnesses_degenerate(
    nodes: &[[f64; 3]],
    connectivity: &[[usize; 3]],
    directors: &[[f64; 3]],
    thickness: f64,
    mat: &IsotropicElastic,
) -> Vec<ElementStiffness> {
    connectivity
        .iter()
        .map(|conn| {
            let elem_nodes = [nodes[conn[0]], nodes[conn[1]], nodes[conn[2]]];
            let elem_dirs = [directors[conn[0]], directors[conn[1]], directors[conn[2]]];
            let elem_th = [thickness; 3];
            shell_element_stiffness_degenerate(&elem_nodes, &elem_dirs, &elem_th, mat)
        })
        .collect()
}

/// ANS-membrane counterpart of [`build_shell_stiffnesses_degenerate`]: one
/// per-element stiffness via the curved substrate with the assumed-natural-strain
/// **membrane** field active ([`shell_element_stiffness_degenerate_ans`], task
/// 4069). Identical wiring to [`build_shell_stiffnesses_degenerate`] — same
/// per-node directors, same uniform thickness — so a benchmark can run the
/// non-ANS and ANS degenerate elements on the IDENTICAL mesh / BCs / loads and
/// observe the membrane-locking cure end-to-end (the ANS field softens the
/// over-stiff response strictly toward the reference).
fn build_shell_stiffnesses_degenerate_ans(
    nodes: &[[f64; 3]],
    connectivity: &[[usize; 3]],
    directors: &[[f64; 3]],
    thickness: f64,
    mat: &IsotropicElastic,
) -> Vec<ElementStiffness> {
    connectivity
        .iter()
        .map(|conn| {
            let elem_nodes = [nodes[conn[0]], nodes[conn[1]], nodes[conn[2]]];
            let elem_dirs = [directors[conn[0]], directors[conn[1]], directors[conn[2]]];
            let elem_th = [thickness; 3];
            shell_element_stiffness_degenerate_ans(&elem_nodes, &elem_dirs, &elem_th, mat)
        })
        .collect()
}

/// Bubble counterpart of [`build_shell_stiffnesses_degenerate_ans`]: one
/// per-element stiffness via the curved substrate with both the
/// assumed-natural-strain **membrane** field and the **rotation-bubble** K_NB
/// coupling active ([`shell_element_stiffness_degenerate_ans_bubble`], task 4065).
/// Identical wiring to [`build_shell_stiffnesses_degenerate_ans`] — same per-node
/// directors, same uniform thickness — so a benchmark can run the ANS and
/// ANS+bubble elements on the IDENTICAL mesh / BCs / loads and observe the
/// bubble-coupling improvement end-to-end (the K_NB coupling strictly softens
/// K_assembled toward the reference on curved benchmarks).
fn build_shell_stiffnesses_degenerate_ans_bubble(
    nodes: &[[f64; 3]],
    connectivity: &[[usize; 3]],
    directors: &[[f64; 3]],
    thickness: f64,
    mat: &IsotropicElastic,
) -> Vec<ElementStiffness> {
    connectivity
        .iter()
        .map(|conn| {
            let elem_nodes = [nodes[conn[0]], nodes[conn[1]], nodes[conn[2]]];
            let elem_dirs = [directors[conn[0]], directors[conn[1]], directors[conn[2]]];
            let elem_th = [thickness; 3];
            shell_element_stiffness_degenerate_ans_bubble(&elem_nodes, &elem_dirs, &elem_th, mat)
        })
        .collect()
}

/// Unit-normalize a 3-vector (directors must be unit-norm for the degenerate
/// element). Falls back to `+z` for a (near-)zero vector.
fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n > 1e-30 {
        [v[0] / n, v[1] / n, v[2] / n]
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Build the `AssemblyElement` handle slice for `assemble_global_stiffness`.
///
/// `AssemblyElement<'a>` borrows both `connectivity` and `stiffness` — so
/// both must outlive the returned vec. This helper is intentionally kept
/// separate from `build_shell_stiffnesses` to satisfy Rust's lifetime rules:
/// the caller must own the `Vec<ElementStiffness>` on its stack before
/// calling this helper.
///
/// # Arguments
///
/// * `connectivity` — element node indices (same slice used to build stiffness)
/// * `stiffness` — per-element stiffness matrices (output of
///   `build_shell_stiffnesses`)
///
/// # Returns
///
/// `Vec<AssemblyElement<'_>>` in the same order as `connectivity`.
///
/// # Panics
///
/// Panics unless there is exactly one stiffness per connectivity entry: a
/// shorter slice would silently drop elements and read a too-soft, plausible-
/// looking response.
fn assembly_elements_for<'a>(
    connectivity: &'a [[usize; 3]],
    stiffness: &'a [ElementStiffness],
) -> Vec<AssemblyElement<'a>> {
    assert_eq!(
        stiffness.len(),
        connectivity.len(),
        "assembly_elements_for: {} element stiffnesses for {} triangles",
        stiffness.len(),
        connectivity.len()
    );
    connectivity
        .iter()
        .zip(stiffness.iter())
        .enumerate()
        .map(|(i, (conn, k_e))| AssemblyElement {
            id: i,
            connectivity: conn,
            k_e,
        })
        .collect()
}

/// Build the pinched-cylinder octant symmetry Dirichlet BCs for the 1/8
/// octant model (θ ∈ [0, π/2], z ∈ [0, L/2]).
///
/// # Arguments
///
/// * `nodes` — node coordinates (`nodes[k]` is the 3-D position of node `k`)
/// * `l` — total cylinder length; the diaphragm plane is at `z = l/2`
/// * `tol` — node-on-boundary detection tolerance.  **Must be strictly less
///   than half the smallest inter-node spacing** in the mesh; exceeding this
///   bound silently over-constrains interior nodes and produces a spuriously
///   stiff solution that may still satisfy loose smoke-test bounds.  In
///   debug builds, a `debug_assert` checks this invariant by computing the
///   minimum pairwise node distance (O(n²), negligible for small test meshes).
///   Typical values: `1.0` for R=300, L=600; `0.1` for R=1, L=2.
///
/// # BC groups
///
/// ## Diaphragm end (z=L/2): MacNeal-Harder "rigid end diaphragm" condition
///
/// The end ring is rigid IN ITS OWN PLANE and free to slide axially: the
/// diaphragm pins the in-plane translations
///   u_x = 0, u_y = 0
/// and leaves the axial u_z free, matching the roof helper's in-plane
/// diaphragm in this file (`roof_quadrant_symmetry_bcs`). Pinning the axial
/// u_z instead (and leaving the in-plane translations free) lets the ring
/// ovalize, which the rigid diaphragm forbids.
///
/// θ_z = 0 (torsion) is added for numerical robustness at interior diaphragm
/// nodes not already stabilised by the symmetry-plane BCs.
///
/// ## Symmetry at y=0 (θ=0): xz-plane
///   u_y=0, θ_x=0, θ_z=0
///
/// ## Symmetry at x=0 (θ=π/2): yz-plane
///   u_x=0, θ_y=0, θ_z=0
///
/// ## Mid-span mirror symmetry at z=0
///
/// Mirror symmetry about the z=0 plane pins the axial translation and, because
/// the rotation is a pseudo-vector, both in-plane rotation components at EVERY
/// z=0 node:
///   u_z = 0, θ_x = 0, θ_y = 0
///
/// Cross-reference: reviewer escalation `esc-3034-165`.
fn pinched_cylinder_octant_symmetry_bcs(nodes: &[[f64; 3]], l: f64, tol: f64) -> Vec<DirichletBc> {
    // Guard: tol must be < 0.5 * min_spacing so no interior node is
    // accidentally captured as a boundary node.  Only active in debug builds;
    // O(n²) over the node count (negligible for small test meshes).
    if cfg!(debug_assertions) {
        let mut min_sq = f64::INFINITY;
        for i in 0..nodes.len() {
            for j in (i + 1)..nodes.len() {
                let dx = nodes[i][0] - nodes[j][0];
                let dy = nodes[i][1] - nodes[j][1];
                let dz = nodes[i][2] - nodes[j][2];
                let sq = dx * dx + dy * dy + dz * dz;
                if sq < min_sq {
                    min_sq = sq;
                }
            }
        }
        debug_assert!(
            min_sq > 0.0,
            "pinched_cylinder_octant_symmetry_bcs: mesh contains coincident nodes"
        );
        debug_assert!(
            tol * tol < 0.25 * min_sq,
            "pinched_cylinder_octant_symmetry_bcs: tol={:.4e} >= 0.5*min_spacing={:.4e}; \
             tol must be < half the smallest inter-node distance to avoid \
             pinning interior nodes as boundary nodes",
            tol,
            min_sq.sqrt() * 0.5,
        );
    }

    let mut bcs = Vec::new();
    for (node, n) in nodes.iter().enumerate() {
        let is_diaphragm = (n[2] - l / 2.0).abs() < tol; // z=L/2 end ring
        let is_y0 = n[1].abs() < tol; // θ=0 symmetry plane
        let is_x0 = n[0].abs() < tol; // θ=π/2 symmetry plane
        let is_z0 = n[2].abs() < tol; // z=0 mid-span plane

        let dof = |d: usize| node * 6 + d;

        if is_diaphragm {
            bcs.push(DirichletBc {
                dof: dof(0),
                value: 0.0,
            }); // u_x = 0 (in-plane rigid)
            bcs.push(DirichletBc {
                dof: dof(1),
                value: 0.0,
            }); // u_y = 0 (in-plane rigid)
            bcs.push(DirichletBc {
                dof: dof(5),
                value: 0.0,
            }); // θ_z = 0 (torsion)
        }
        if is_y0 {
            bcs.push(DirichletBc {
                dof: dof(1),
                value: 0.0,
            }); // u_y
            bcs.push(DirichletBc {
                dof: dof(3),
                value: 0.0,
            }); // θ_x
            bcs.push(DirichletBc {
                dof: dof(5),
                value: 0.0,
            }); // θ_z
        }
        if is_x0 {
            bcs.push(DirichletBc {
                dof: dof(0),
                value: 0.0,
            }); // u_x
            bcs.push(DirichletBc {
                dof: dof(4),
                value: 0.0,
            }); // θ_y
            bcs.push(DirichletBc {
                dof: dof(5),
                value: 0.0,
            }); // θ_z
        }
        if is_z0 {
            bcs.push(DirichletBc {
                dof: dof(2),
                value: 0.0,
            }); // u_z = 0
            bcs.push(DirichletBc {
                dof: dof(3),
                value: 0.0,
            }); // θ_x = 0 (mirror of the rotation pseudo-vector)
            bcs.push(DirichletBc {
                dof: dof(4),
                value: 0.0,
            }); // θ_y = 0 (mirror of the rotation pseudo-vector)
        }
    }
    bcs
}

// ─── step-2: pinched cylinder (MacNeal-Harder §3.3) ─────────────────────────

/// Pinched cylinder smoke test — geometry from MacNeal-Harder (1985) §3.3.
///
/// **MITC3 (flat-facet) capability test, NOT a validated benchmark.**
/// The band here documents observed bare-MITC3 behaviour on a 4×4 octant mesh
/// — roughly 7× under the published reference. Flat MITC3+ reads 0.285 of the
/// reference on this mesh and the curved degenerate+ANS+bubble stack 0.270 (see
/// `curved_stack_is_never_meaningfully_more_accurate_than_flat_mitc3_plus_on_curved_benchmarks`).
/// See the file header in `shell_assembly.rs` for the K_NB ≡ 0 proof that
/// flat-facet bubble enrichment is mathematically inert.
///
/// A thin cylindrical shell (R=300, L=600, t=3, E=3×10⁶, ν=0.3) is
/// loaded by two equal and opposite radial point loads P=1 at the midspan
/// (z=0). By 1/8 octant symmetry (z ∈ [0, L/2], θ ∈ [0, π/2]) the
/// octant model applies P/4 at the loaded corner (θ=π/2, z=0).
///
/// # Boundary conditions
///
/// | Plane | Physical role | Constrained DOFs |
/// |-------|---------------|-----------------|
/// | z=L/2 | Rigid diaphragm end | u_x=0, u_y=0, θ_z=0 |
/// | y=0   | θ=0 symmetry (xz-plane) | u_y=0, θ_x=0, θ_z=0 |
/// | x=0   | θ=π/2 symmetry (yz-plane) | u_x=0, θ_y=0, θ_z=0 |
/// | z=0   | Mid-span symmetry | u_z=0, θ_x=0, θ_y=0 |
///
/// # Smoke-test envelope (bare MITC3, flat-facet)
///
/// MacNeal-Harder (1985) reference: **1.8248×10⁻⁵**.
/// Observed bare-MITC3 4×4 octant displacement: **2.5191×10⁻⁶** (ratio 0.138,
/// ~7.2× under).
/// Acceptance band: `[1.5×10⁻⁶, 6.1×10⁻⁶]` — it sits 1.68× below and 2.42×
/// above the observed value, a window that absorbs normal numerical drift. It
/// is a bare-MITC3 regression pin, not an accuracy claim.
#[test]
fn pinched_cylinder_octant_smoke_test_radial_displacement_is_finite_and_inward() {
    const R: f64 = 300.0;
    const L: f64 = 600.0;
    const T: f64 = 3.0;
    const NX: usize = 4; // θ-direction divisions
    const NY: usize = 4; // z-direction divisions
    const P: f64 = 1.0; // total applied load
    const MACNEAL_HARDER_REF: f64 = 1.8248e-5;
    // Bare-MITC3 observed value is 2.5191e-6; the band sits 1.68× below and
    // 2.42× above it.
    const LOWER: f64 = 1.5e-6;
    const UPPER: f64 = 6.1e-6;

    let mat = IsotropicElastic {
        youngs_modulus: 3e6,
        poisson_ratio: 0.3,
    };

    // Mesh: nodes at (R·cos θ, R·sin θ, z).
    let (nodes, connectivity) = cylinder_octant_mesh(NX, NY, R, L);
    let n_nodes = nodes.len();

    // Build per-element stiffness via the production code path.
    let stiffness = build_shell_stiffnesses(&nodes, &connectivity, T, &mat);
    let elements = assembly_elements_for(&connectivity, &stiffness);

    // Build Dirichlet BCs (octant symmetry + rigid end diaphragm).
    // Tolerance 1.0 is well within each mesh spacing (~75 for z, ~115 arc-len
    // for θ at R=300), so node-on-boundary detection is exact for this mesh.
    // Full BC rationale lives in `pinched_cylinder_octant_symmetry_bcs`.
    let tol = 1.0_f64;
    let bcs = pinched_cylinder_octant_symmetry_bcs(&nodes, L, tol);

    // Load node: corner at (0, R, 0) = θ=π/2, z=0.
    // Both is_x0 and is_z0 apply → only u_y is free after BCs.
    let load_node = nodes
        .iter()
        .position(|n| n[0].abs() < tol && (n[1] - R).abs() < tol && n[2].abs() < tol)
        .expect("load node (0, R, 0) not found in mesh");

    // Radially inward load: F_y = -P/4 (by 1/8 octant symmetry, see plan).
    let point_loads = vec![(load_node * 6 + 1, -P / 4.0)];

    let u = solve_shell_system(&elements, n_nodes, &bcs, &point_loads);

    // Radial displacement = -u_y (inward = positive).
    let radial_disp = -u[load_node * 6 + 1];

    assert!(
        radial_disp.is_finite(),
        "pinched cylinder: radial_disp = {radial_disp} is not finite"
    );
    assert!(
        radial_disp > 0.0,
        "pinched cylinder: radial_disp = {radial_disp:.4e} \
         must be positive (inward) under inward radial load; sign reversal \
         indicates a BC or load-direction bug"
    );
    assert!(
        (LOWER..=UPPER).contains(&radial_disp),
        "pinched cylinder: radial_disp = {radial_disp:.6e} \
         outside bare-MITC3 envelope [{LOWER:.1e}, {UPPER:.1e}] \
         (MacNeal-Harder reference {MACNEAL_HARDER_REF:.4e}; bare MITC3 ~7.2× under)."
    );
}

// ─── mesh helpers ────────────────────────────────────────────────────────────

/// Mesh the 1/8 octant of a pinched cylinder.
///
/// # Geometry
///
/// Cylindrical mid-surface: θ ∈ [0, π/2], z ∈ [0, L/2], radius `r`, total
/// length `l`. Node positions: `(r·cos θ, r·sin θ, z)` with θ and z
/// uniformly spaced.
///
/// # Parameters
///
/// * `nx` — θ-direction divisions (columns); produces `nx+1` nodes per row
/// * `ny` — z-direction divisions (rows); produces `ny+1` node rows
/// * `r` — cylinder radius
/// * `l` — total cylinder length (half-span in z is `l/2`)
///
/// # Outputs
///
/// `(nodes, connectivity)` where `nodes[k]` is the 3-D position of node `k`
/// and `connectivity[e]` gives the three node indices for triangle `e`.
///
/// # Node ordering
///
/// Row-major (z varies slowly, θ varies fast):
/// `node(i, j) = i*(nx+1) + j`, `i` = z-index ∈ [0, ny], `j` = θ-index ∈ [0, nx].
///
/// # Element count
///
/// `2·nx·ny` MITC3 triangles — each quad cell split along the A→D diagonal.
fn cylinder_octant_mesh(nx: usize, ny: usize, r: f64, l: f64) -> (Vec<[f64; 3]>, Vec<[usize; 3]>) {
    use std::f64::consts::FRAC_PI_2;

    let mut nodes = Vec::with_capacity((nx + 1) * (ny + 1));
    for i in 0..=ny {
        let z = i as f64 * (l / 2.0) / ny as f64;
        for j in 0..=nx {
            let theta = j as f64 * FRAC_PI_2 / nx as f64;
            nodes.push([r * theta.cos(), r * theta.sin(), z]);
        }
    }

    let mut connectivity = Vec::with_capacity(2 * nx * ny);
    for i in 0..ny {
        for j in 0..nx {
            // Four corners of the rectangular cell (i, j):
            //   A───B      i+1: C, D
            //   │   │      i:   A, B
            //   C───D      j:   left/right (θ)
            let a = i * (nx + 1) + j; // (i, j)
            let b = i * (nx + 1) + (j + 1); // (i, j+1)
            let c = (i + 1) * (nx + 1) + j; // (i+1, j)
            let d = (i + 1) * (nx + 1) + (j + 1); // (i+1, j+1)
            // Split along A→D diagonal: two counter-clockwise triangles.
            connectivity.push([a, b, d]);
            connectivity.push([a, d, c]);
        }
    }

    (nodes, connectivity)
}

/// Mesh the 1/4 quadrant of the MacNeal-Harder Scordelis-Lo cylindrical roof.
///
/// # Geometry
///
/// Cylindrical mid-surface: θ ∈ [0°, 40°], x ∈ [0, L/2], R=25, L=50.
///
/// Node positions: `(x, R·sin θ, R·cos θ)` where:
/// - x is the cylinder axis (horizontal)
/// - z = R·cos θ is the vertical (upward) coordinate — gravity = −z
/// - Crown (θ=0): `(x, 0, R)` — top of roof
/// - Free edge (θ=40°): `(x, R·sin 40°, R·cos 40°)`
///
/// # Node ordering
///
/// Row-major (x varies slowly, θ varies fast):
/// `node(i, j) = i*(nx+1) + j`, `i` = x-index ∈ [0, ny], `j` = θ-index ∈ [0, nx].
///
/// # Element count
///
/// `2·nx·ny` MITC3 triangles — each quad cell split along the A→D diagonal.
fn roof_quadrant_mesh(nx: usize, ny: usize) -> (Vec<[f64; 3]>, Vec<[usize; 3]>) {
    const R: f64 = 25.0;
    const L: f64 = 50.0;
    let theta_max = 40.0_f64.to_radians();

    // Nodes: i = axial (x) index, j = angular (θ) index.
    let mut nodes = Vec::with_capacity((nx + 1) * (ny + 1));
    for i in 0..=ny {
        let x = i as f64 * (L / 2.0) / ny as f64;
        for j in 0..=nx {
            let theta = j as f64 * theta_max / nx as f64;
            nodes.push([x, R * theta.sin(), R * theta.cos()]);
        }
    }

    // Connectivity: split each quad cell into two CCW triangles.
    let mut connectivity = Vec::with_capacity(2 * nx * ny);
    for i in 0..ny {
        for j in 0..nx {
            let a = i * (nx + 1) + j; // (i,   j)
            let b = i * (nx + 1) + (j + 1); // (i,   j+1)
            let c = (i + 1) * (nx + 1) + j; // (i+1, j)
            let d = (i + 1) * (nx + 1) + (j + 1); // (i+1, j+1)
            connectivity.push([a, b, d]);
            connectivity.push([a, d, c]);
        }
    }

    (nodes, connectivity)
}

/// Mesh the 1/4 quadrant of the MacNeal-Harder hemisphere benchmark.
///
/// # Geometry
///
/// Spherical mid-surface with 18° polar cut-out:
/// - φ (polar) ∈ [18°, 90°] — from near-pole cut-out to equator
/// - θ (azimuthal) ∈ [0°, 90°] — quarter of the full hemisphere
/// - R = 10 (fixed by the benchmark)
///
/// Node positions: `(R·sin φ·cos θ, R·sin φ·sin θ, R·cos φ)`.
///
/// # Node ordering
///
/// Row-major (φ varies slowly, θ varies fast):
/// `node(i, j) = i*(ny+1) + j`, `i` = φ-index ∈ [0, nx], `j` = θ-index ∈ [0, ny].
///
/// - φ=90° equator (i=nx): z≈0, positioned at (R·sin φ·cos θ, R·sin φ·sin θ, 0)
/// - Equator corner at (R,0,0): node (nx, 0) = nx*(ny+1), at φ=90°, θ=0°
///
/// # Element count
///
/// `2·nx·ny` MITC3 triangles — each quad cell split along the A→D diagonal.
fn hemisphere_quadrant_mesh(nx: usize, ny: usize) -> (Vec<[f64; 3]>, Vec<[usize; 3]>) {
    use std::f64::consts::FRAC_PI_2;
    const R: f64 = 10.0;
    let phi_min = 18.0_f64.to_radians();
    let phi_max = FRAC_PI_2; // 90°

    // Nodes: i = polar (φ) index, j = azimuthal (θ) index.
    let mut nodes = Vec::with_capacity((nx + 1) * (ny + 1));
    for i in 0..=nx {
        let phi = phi_min + i as f64 * (phi_max - phi_min) / nx as f64;
        let sin_phi = phi.sin();
        let cos_phi = phi.cos();
        for j in 0..=ny {
            let theta = j as f64 * FRAC_PI_2 / ny as f64;
            nodes.push([
                R * sin_phi * theta.cos(),
                R * sin_phi * theta.sin(),
                R * cos_phi,
            ]);
        }
    }

    // Connectivity: split each quad cell (i, j) into two CCW triangles.
    // Cell corners, where rows are φ (i) and columns are θ (j):
    //   A───B      i:   A, B     A = node(i,   j)
    //   │   │      i+1: C, D     B = node(i,   j+1)
    //   C───D                    C = node(i+1, j)
    //                             D = node(i+1, j+1)
    let mut connectivity = Vec::with_capacity(2 * nx * ny);
    for i in 0..nx {
        for j in 0..ny {
            let a = i * (ny + 1) + j; // (i,   j)
            let b = i * (ny + 1) + (j + 1); // (i,   j+1)
            let c = (i + 1) * (ny + 1) + j; // (i+1, j)
            let d = (i + 1) * (ny + 1) + (j + 1); // (i+1, j+1)
            connectivity.push([a, b, d]);
            connectivity.push([a, d, c]);
        }
    }

    (nodes, connectivity)
}

/// Mirror-symmetry Dirichlet BCs for the MacNeal-Harder hemisphere quadrant
/// model.
///
/// The hemisphere quadrant (x≥0, y≥0) has two symmetry planes. The alternating
/// ±P loads at the four equator points (see [`hemisphere_quadrant_loads`]) are
/// mirror images of each other across both planes, so the planes carry
/// mirror-SYMMETRY conditions:
///
/// | Plane      | Physical role | Constrained DOFs          |
/// |------------|---------------|---------------------------|
/// | x=0 (θ=90°) | x-mirror     | u_x=0, θ_y=0, θ_z=0      |
/// | y=0 (θ=0°)  | y-mirror     | u_y=0, θ_x=0, θ_z=0      |
///
/// `tol` must be well below the mesh spacing so no interior node is
/// accidentally pinned as a boundary node.  On the 4×4 quadrant mesh
/// `tol=0.5` is well inside every inter-node arc-length.
fn hemisphere_quadrant_symmetry_bcs(nodes: &[[f64; 3]], tol: f64) -> Vec<DirichletBc> {
    let mut bcs = Vec::new();
    for (node, n) in nodes.iter().enumerate() {
        let dof = |d: usize| node * 6 + d;
        let is_x0 = n[0].abs() < tol; // θ=90° meridian
        let is_y0 = n[1].abs() < tol; // θ=0°  meridian
        if is_x0 {
            bcs.push(DirichletBc { dof: dof(0), value: 0.0 }); // u_x = 0
            bcs.push(DirichletBc { dof: dof(4), value: 0.0 }); // θ_y = 0
            bcs.push(DirichletBc { dof: dof(5), value: 0.0 }); // θ_z = 0
        }
        if is_y0 {
            bcs.push(DirichletBc { dof: dof(1), value: 0.0 }); // u_y = 0
            bcs.push(DirichletBc { dof: dof(3), value: 0.0 }); // θ_x = 0
            bcs.push(DirichletBc { dof: dof(5), value: 0.0 }); // θ_z = 0
        }
    }
    bcs
}

/// Point loads of the MacNeal-Harder hemisphere quadrant model, as
/// `(dof_index, force)` pairs: `+1.0` F_x at the equator point `(R, 0, 0)`
/// (outward) and `−1.0` F_y at `(0, R, 0)` (inward).
///
/// MacNeal-Harder load the full hemisphere with alternating ±2 radial point
/// loads at four equator points. Each of those points lies on a symmetry plane
/// of the quadrant, so the quadrant carries half of each load: P/2 = 1 at each
/// of its two points.
///
/// The first entry is the load at `(R, 0, 0)`; its DOF index is also the u_x DOF
/// whose displacement MacNeal-Harder report (reference 0.0940).
///
/// # Panics
///
/// Panics if either equator point is missing from the mesh — use a `tol` well
/// below the mesh spacing.
fn hemisphere_quadrant_loads(nodes: &[[f64; 3]], r: f64, tol: f64) -> Vec<(usize, f64)> {
    let node_at = |x: f64, y: f64| {
        nodes
            .iter()
            .position(|n| (n[0] - x).abs() < tol && (n[1] - y).abs() < tol && n[2].abs() < tol)
            .unwrap_or_else(|| panic!("hemisphere_quadrant_loads: ({x}, {y}, 0) not in mesh"))
    };
    vec![(node_at(r, 0.0) * 6, 1.0), (node_at(0.0, r) * 6 + 1, -1.0)]
}

/// One MacNeal-Harder curved-shell benchmark, fully specified (mesh, analytic
/// directors, section, BCs, loads, measured response and published reference),
/// so a test can run any element formulation on the IDENTICAL model and compare
/// the resulting `response / reference` ratios.
///
/// `response_sign` is chosen so that `response_sign · u[response_dof]` is
/// positive in the load direction; the published references are positive.
struct CurvedShellBenchmark {
    nodes: Vec<[f64; 3]>,
    connectivity: Vec<[usize; 3]>,
    /// Analytic unit through-thickness normals, one per node.
    directors: Vec<[f64; 3]>,
    thickness: f64,
    material: IsotropicElastic,
    bcs: Vec<DirichletBc>,
    loads: Vec<(usize, f64)>,
    response_dof: usize,
    response_sign: f64,
    reference: f64,
}

impl CurvedShellBenchmark {
    /// Solve this benchmark with the given per-element stiffness (one entry per
    /// triangle of `connectivity`) and return the measured response, positive in
    /// the load direction.
    fn response(&self, stiffness: &[ElementStiffness]) -> f64 {
        let elements = assembly_elements_for(&self.connectivity, stiffness);
        let u = solve_shell_system(&elements, self.nodes.len(), &self.bcs, &self.loads);
        self.response_sign * u[self.response_dof]
    }

    /// [`Self::response`] as a fraction of the published reference.
    fn ratio(&self, stiffness: &[ElementStiffness]) -> f64 {
        self.response(stiffness) / self.reference
    }

    /// The reference ratio of the flat-facet MITC3+ element, the production
    /// shell kernel.
    fn flat_mitc3_plus_ratio(&self) -> f64 {
        self.ratio(&build_shell_stiffnesses_mitc3_plus(
            &self.nodes,
            &self.connectivity,
            self.thickness,
            &self.material,
        ))
    }

    /// The reference ratio of the full curved stack: degenerate substrate +
    /// ANS membrane + rotation bubble, fed this benchmark's analytic directors.
    fn curved_stack_ratio(&self) -> f64 {
        self.ratio(&build_shell_stiffnesses_degenerate_ans_bubble(
            &self.nodes,
            &self.connectivity,
            &self.directors,
            self.thickness,
            &self.material,
        ))
    }

    /// The reference ratio of each of the five three-node shell kernels on this
    /// benchmark, labelled: bare MITC3, flat MITC3+, and the degenerate family
    /// (substrate, + ANS membrane, + ANS membrane + rotation bubble) fed this
    /// benchmark's analytic directors.
    fn every_kernel_ratio(&self) -> [(&'static str, f64); 5] {
        let (nodes, conn, dirs) = (&self.nodes, &self.connectivity, &self.directors);
        let (t, mat) = (self.thickness, &self.material);
        [
            (
                "bare MITC3",
                self.ratio(&build_shell_stiffnesses(nodes, conn, t, mat)),
            ),
            ("MITC3+", self.flat_mitc3_plus_ratio()),
            (
                "degenerate",
                self.ratio(&build_shell_stiffnesses_degenerate(
                    nodes, conn, dirs, t, mat,
                )),
            ),
            (
                "degenerate+ANS",
                self.ratio(&build_shell_stiffnesses_degenerate_ans(
                    nodes, conn, dirs, t, mat,
                )),
            ),
            ("degenerate+ANS+bubble", self.curved_stack_ratio()),
        ]
    }
}

/// The MacNeal-Harder hemisphere benchmark on an `n × n` quadrant mesh (R=10,
/// t=0.04, E=6.825×10⁷, ν=0.3, 18° polar cut-out); the response is the radial
/// displacement u_x at the loaded equator point (R, 0, 0), reference 0.0940.
///
/// Node `(R, 0, 0)` is `n(n+1)` in the documented row-major ordering of
/// [`hemisphere_quadrant_mesh`] (equator row `i = n`, `j = 0`).
fn hemisphere_benchmark(n: usize) -> CurvedShellBenchmark {
    const R: f64 = 10.0;
    let (nodes, connectivity) = hemisphere_quadrant_mesh(n, n);
    // tol=0.1 is well below half the smallest inter-node spacing up to 16×16
    // (about 0.30 along the φ=18° cut-out edge).
    let tol = 0.1_f64;
    let bcs = hemisphere_quadrant_symmetry_bcs(&nodes, tol);
    let directors = nodes.iter().map(|&p| normalize3(p)).collect();

    let response_node = n * (n + 1);
    let p = nodes[response_node];
    assert!(
        (p[0] - R).abs() < tol && p[1].abs() < tol && p[2].abs() < tol,
        "hemisphere_benchmark({n}): node {response_node} is {p:?}, expected (R, 0, 0)"
    );
    let loads = hemisphere_quadrant_loads(&nodes, R, tol);
    assert_eq!(
        loads[0].0,
        response_node * 6,
        "hemisphere_benchmark({n}): the +F_x load must sit at the response node"
    );

    CurvedShellBenchmark {
        nodes,
        connectivity,
        directors,
        thickness: 0.04,
        material: IsotropicElastic {
            youngs_modulus: 6.825e7,
            poisson_ratio: 0.3,
        },
        bcs,
        loads,
        response_dof: response_node * 6,
        response_sign: 1.0,
        reference: 0.0940,
    }
}

/// The MacNeal-Harder pinched-cylinder benchmark on an `n × n` octant mesh
/// (R=300, L=600, t=3, E=3×10⁶, ν=0.3); the response is the inward radial
/// displacement −u_y at the loaded point (0, R, 0), reference 1.8248×10⁻⁵.
///
/// Node `(0, R, 0)` is `n` in the documented row-major ordering of
/// [`cylinder_octant_mesh`] (mid-span row `i = 0`, `j = n`).
fn pinched_cylinder_benchmark(n: usize) -> CurvedShellBenchmark {
    const R: f64 = 300.0;
    const L: f64 = 600.0;
    let (nodes, connectivity) = cylinder_octant_mesh(n, n, R, L);
    let tol = 1.0_f64;
    let bcs = pinched_cylinder_octant_symmetry_bcs(&nodes, L, tol);
    let directors = nodes
        .iter()
        .map(|p| normalize3([p[0], p[1], 0.0]))
        .collect();

    let load_node = n;
    let p = nodes[load_node];
    assert!(
        p[0].abs() < tol && (p[1] - R).abs() < tol && p[2].abs() < tol,
        "pinched_cylinder_benchmark({n}): node {load_node} is {p:?}, expected (0, R, 0)"
    );

    CurvedShellBenchmark {
        nodes,
        connectivity,
        directors,
        thickness: 3.0,
        material: IsotropicElastic {
            youngs_modulus: 3e6,
            poisson_ratio: 0.3,
        },
        bcs,
        // The P = 1 radial pinch load, one quarter of it at the octant's corner.
        loads: vec![(load_node * 6 + 1, -0.25)],
        response_dof: load_node * 6 + 1,
        response_sign: -1.0,
        reference: 1.8248e-5,
    }
}

/// The MacNeal-Harder Scordelis-Lo roof benchmark on an `n × n` quadrant mesh
/// (R=25, L=50, t=0.25, E=4.32×10⁸, ν=0, gravity 90 per unit area); the
/// response is the downward deflection −u_z at the free-edge centre
/// (x = L/2, θ = 40°), reference 0.3024.
///
/// The free-edge centre is node `n(n+1) + n` in the documented row-major
/// ordering of [`roof_quadrant_mesh`] (axial row `i = n`, `j = n`).
fn scordelis_lo_benchmark(n: usize) -> CurvedShellBenchmark {
    const R: f64 = 25.0;
    const L: f64 = 50.0;
    let (nodes, connectivity) = roof_quadrant_mesh(n, n);
    let tol = 0.3_f64;
    let bcs = roof_quadrant_symmetry_bcs(&nodes, L, tol);
    let loads = roof_quadrant_gravity_loads(&nodes, &connectivity, 90.0);
    let directors = nodes
        .iter()
        .map(|p| normalize3([0.0, p[1], p[2]]))
        .collect();

    let free_edge_centre = n * (n + 1) + n;
    let p = nodes[free_edge_centre];
    let theta = 40.0_f64.to_radians();
    assert!(
        (p[0] - L / 2.0).abs() < tol
            && (p[1] - R * theta.sin()).abs() < tol
            && (p[2] - R * theta.cos()).abs() < tol,
        "scordelis_lo_benchmark({n}): node {free_edge_centre} is {p:?}, expected the \
         free-edge centre (L/2, R·sin 40°, R·cos 40°)"
    );

    CurvedShellBenchmark {
        nodes,
        connectivity,
        directors,
        thickness: 0.25,
        material: IsotropicElastic {
            youngs_modulus: 4.32e8,
            poisson_ratio: 0.0,
        },
        bcs,
        loads,
        response_dof: free_edge_centre * 6 + 2,
        response_sign: -1.0,
        reference: 0.3024,
    }
}

/// Mesh the helicoid mid-surface of the MacNeal-Harder twisted cantilever beam.
///
/// # Geometry
///
/// The beam runs along z from 0 to L=12. Each cross-section at height `z` is a
/// line of width w=1.1, rotated about the z-axis by angle α(z) = (π/2)·z/L.
///
/// Node positions: `(s·cos α, s·sin α, z)` where `s ∈ [−w/2, +w/2]`.
///
/// # Node ordering
///
/// Row-major (z varies slowly, width varies fast):
/// `node(i, j) = i*(ny+1) + j`, `i` = z-index ∈ [0, nz], `j` = width-index ∈ [0, ny].
///
/// - Root (i=0, z=0): nodes 0..=ny, at (s·cos 0, s·sin 0, 0) = (s, 0, 0).
/// - Tip (i=nz, z=L): nodes nz*(ny+1)..=nz*(ny+1)+ny, at (s·cos(π/2), s·sin(π/2), L)
///   = (0, s, L).
/// - Centroid at root (j=ny/2, s=0): (0, 0, 0). Centroid at tip: (0, 0, L).
///
/// # Element count
///
/// `2·nz·ny` MITC3 triangles — each quad cell split along the A→D diagonal.
fn twisted_beam_mesh(nz: usize, ny: usize) -> (Vec<[f64; 3]>, Vec<[usize; 3]>) {
    use std::f64::consts::FRAC_PI_2;
    const L: f64 = 12.0;
    const W: f64 = 1.1;

    // Nodes: i = z-index, j = width-index.
    let mut nodes = Vec::with_capacity((nz + 1) * (ny + 1));
    for i in 0..=nz {
        let z = i as f64 * L / nz as f64;
        let alpha = FRAC_PI_2 * z / L; // twist angle: 0 at root, π/2 at tip
        for j in 0..=ny {
            let s = (j as f64 / ny as f64 - 0.5) * W; // width param: -W/2..+W/2
            nodes.push([s * alpha.cos(), s * alpha.sin(), z]);
        }
    }

    // Connectivity: split each quad cell (i, j) into two CCW triangles.
    let mut connectivity = Vec::with_capacity(2 * nz * ny);
    for i in 0..nz {
        for j in 0..ny {
            let a = i * (ny + 1) + j; // (i,   j)
            let b = i * (ny + 1) + (j + 1); // (i,   j+1)
            let c = (i + 1) * (ny + 1) + j; // (i+1, j)
            let d = (i + 1) * (ny + 1) + (j + 1); // (i+1, j+1)
            connectivity.push([a, b, d]);
            connectivity.push([a, d, c]);
        }
    }

    (nodes, connectivity)
}

/// The MacNeal-Harder twisted cantilever on an `nz × ny` helicoid mesh
/// ([`twisted_beam_mesh`]: L=12, w=1.1, t=0.32, E=29×10⁶, ν=0.22), clamped at
/// the root and loaded by F_y = 1 shared equally among the tip nodes; the
/// response is u_y at the tip centroid (0, 0, L), reference
/// [`TWISTED_BEAM_F_Y_TIP_REF`].
///
/// The directors are the analytic unit helicoid normals `∂r/∂s × ∂r/∂z`, which
/// matches the mesh's `[a, b, d]` / `[a, d, c]` winding. The tip centroid is
/// node `nz(ny+1) + ny/2` in the row-major ordering of [`twisted_beam_mesh`],
/// so `ny` must be even.
fn twisted_beam_benchmark(nz: usize, ny: usize) -> CurvedShellBenchmark {
    use std::f64::consts::FRAC_PI_2;
    const L: f64 = 12.0;
    assert!(
        ny % 2 == 0,
        "twisted_beam_benchmark({nz}, {ny}): ny must be even for a tip-centroid node"
    );
    let (nodes, connectivity) = twisted_beam_mesh(nz, ny);
    // tol=0.1 is below half the z-spacing L/nz up to 48×8 (0.125).
    let tol = 0.1_f64;

    let twist_rate = FRAC_PI_2 / L;
    let directors = nodes
        .iter()
        .map(|p| {
            let alpha = twist_rate * p[2];
            let s = p[0] * alpha.cos() + p[1] * alpha.sin();
            normalize3([alpha.sin(), -alpha.cos(), s * twist_rate])
        })
        .collect();

    let bcs = nodes
        .iter()
        .enumerate()
        .filter(|(_, p)| p[2].abs() < tol)
        .flat_map(|(node, _)| {
            (0..6_usize).map(move |d| DirichletBc {
                dof: node * 6 + d,
                value: 0.0,
            })
        })
        .collect();
    let tip_f = 1.0 / (ny + 1) as f64;
    let loads = nodes
        .iter()
        .enumerate()
        .filter(|(_, p)| (p[2] - L).abs() < tol)
        .map(|(node, _)| (node * 6 + 1, tip_f))
        .collect();

    let tip_centroid = nz * (ny + 1) + ny / 2;
    let p = nodes[tip_centroid];
    assert!(
        p[0].abs() < tol && p[1].abs() < tol && (p[2] - L).abs() < tol,
        "twisted_beam_benchmark({nz}, {ny}): node {tip_centroid} is {p:?}, expected (0, 0, L)"
    );

    CurvedShellBenchmark {
        nodes,
        connectivity,
        directors,
        thickness: 0.32,
        material: IsotropicElastic {
            youngs_modulus: 29.0e6,
            poisson_ratio: 0.22,
        },
        bcs,
        loads,
        response_dof: tip_centroid * 6 + 1,
        response_sign: 1.0,
        reference: TWISTED_BEAM_F_Y_TIP_REF,
    }
}

// ─── step-3: Scordelis-Lo roof (MacNeal-Harder §3.4) ─────────────────────────

/// Compute Dirichlet BCs for the Scordelis-Lo roof 1/4-quadrant model.
///
/// Mirrors [`pinched_cylinder_octant_symmetry_bcs`]; the roof's 1/4 model
/// exploits two symmetry planes and one support condition:
///
/// | Plane | Physical role | Constrained DOFs |
/// |-------|---------------|-----------------|
/// | x=0 | Rigid end diaphragm | u_y=0, u_z=0 |
/// | y=0 (θ=0) | Crown / longitudinal mid-plane symmetry | u_y=0, θ_x=0, θ_z=0 |
/// | x=L/2 | Longitudinal midspan (x-symmetry) | u_x=0, θ_y=0 |
///
/// # Arguments
///
/// * `nodes` — node coordinates (`nodes[k]` is the 3-D position of node `k`)
/// * `l` — full cylinder length (the quadrant spans `x ∈ [0, l/2]`);
///   `l/2` is the midspan symmetry plane
/// * `tol` — node-on-boundary detection tolerance; must be strictly less than
///   half the smallest inter-node spacing to avoid pinning interior nodes
fn roof_quadrant_symmetry_bcs(nodes: &[[f64; 3]], l: f64, tol: f64) -> Vec<DirichletBc> {
    let mut bcs = Vec::new();
    for (node, n) in nodes.iter().enumerate() {
        let dof = |d: usize| node * 6 + d;
        let is_crown = n[1].abs() < tol; // y ≈ 0: θ=0 crown symmetry
        let is_diaphragm = n[0].abs() < tol; // x=0: rigid end diaphragm
        let is_midspan = (n[0] - l / 2.0).abs() < tol; // x=L/2: longitudinal midspan symmetry

        // Rigid end diaphragm at x=0.
        //
        // MacNeal-Harder "rigid end diaphragm": the end cross-section is a rigid
        // plate in the yz-plane supported on axial rollers.  The plate constrains
        // in-plane (yz) displacement but allows axial (x) sliding:
        //   u_y = 0  (circumferential: cross-section cannot spread sideways)
        //   u_z = 0  (vertical: cross-section cannot sink)
        //   u_x = FREE (axial: the plate slides freely along the cylinder axis)
        //
        // Note: the axial rigid-body mode is eliminated by the midspan symmetry
        // condition u_x=0 at x=L/2, not by this diaphragm constraint.
        if is_diaphragm {
            bcs.push(DirichletBc { dof: dof(1), value: 0.0 }); // u_y = 0 (circumferential)
            bcs.push(DirichletBc { dof: dof(2), value: 0.0 }); // u_z = 0 (vertical)
        }
        // Crown / longitudinal mid-plane symmetry (θ=0, y=0).
        if is_crown {
            bcs.push(DirichletBc { dof: dof(1), value: 0.0 }); // u_y = 0
            bcs.push(DirichletBc { dof: dof(3), value: 0.0 }); // θ_x = 0
            bcs.push(DirichletBc { dof: dof(5), value: 0.0 }); // θ_z = 0
        }
        // Longitudinal midspan symmetry at x=L/2.
        //
        // x=L/2 is the center of the full roof.  For symmetric gravity loading:
        //   u_x(x=L/2) = 0  (axial displacement antisymmetric about midspan)
        //   θ_y(x=L/2) = 0  (rotation symmetric about midspan)
        //
        // Crucially, u_z is NOT constrained here — the midspan vertical
        // displacement is the quantity we measure (it equals the max deflection).
        if is_midspan {
            bcs.push(DirichletBc { dof: dof(0), value: 0.0 }); // u_x = 0 (antisymmetry)
            bcs.push(DirichletBc { dof: dof(4), value: 0.0 }); // θ_y = 0 (symmetry)
        }
    }
    bcs
}

/// Compute lumped gravity loads for the Scordelis-Lo roof 1/4-quadrant model.
///
/// Each triangular element contributes `area × g / 3` per node as a downward
/// (−z, DOF 2) point load.  Returns `(dof_index, force_value)` pairs ready
/// for [`solve_shell_system`].
///
/// # Arguments
///
/// * `nodes` — node coordinates
/// * `connectivity` — element node indices (`[n0, n1, n2]` per element)
/// * `g` — gravity load per unit area (positive value; loads are applied in −z)
fn roof_quadrant_gravity_loads(
    nodes: &[[f64; 3]],
    connectivity: &[[usize; 3]],
    g: f64,
) -> Vec<(usize, f64)> {
    let mut loads = Vec::new();
    for conn in connectivity {
        let a = nodes[conn[0]];
        let b = nodes[conn[1]];
        let c = nodes[conn[2]];
        // Triangle area = |AB × AC| / 2.
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cross = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let area = (cross[0].powi(2) + cross[1].powi(2) + cross[2].powi(2)).sqrt() / 2.0;
        let f_node = -area * g / 3.0; // downward (−z)
        for &n in conn.iter() {
            loads.push((n * 6 + 2, f_node));
        }
    }
    loads
}

/// Scordelis-Lo roof smoke test — geometry from MacNeal-Harder (1985) §3.4.
///
/// **NOT a validated benchmark** — see file-level docs. Asserts only that
/// the response is finite, signed, and within a wide order-of-magnitude
/// band; bare MITC3 under-predicts the published reference by ~1.4× (flat
/// facets on curved geometry). Flat MITC3+ reads 0.739 of the reference on the
/// same mesh and the curved degenerate+ANS+bubble stack 0.765.
///
/// A cylindrical roof shell (R=25, L=50, t=0.25, semi-angle 80°, E=4.32×10⁸,
/// ν=0.0) loaded by self-weight (gravity 90 per unit area in the −z direction).
///
/// # Coordinate system
///
/// - x: cylinder axis (horizontal)
/// - z: vertical (upward); gravity = −z
/// - Node position: `(x, R·sin θ, R·cos θ)`
///   - Crown (θ=0): `(x, 0, R)` — top of roof, y=0
///   - Free edge (θ=40°): `(x, R·sin 40°, R·cos 40°)` — side of roof
///
/// # Quadrant model: θ ∈ [0°,40°], x ∈ [0, L/2]
///
/// The full roof has diaphragm supports at x=0 AND x=L=50 (both ends), with
/// maximum deflection at the longitudinal center (x=L/2=25). The 1/4 model
/// exploits x-symmetry (x ∈ [0, L/2]) and θ-symmetry (θ ∈ [0°, 40°]):
///
/// | Plane | Physical role | Constrained DOFs |
/// |-------|---------------|-----------------|
/// | x=0   | Rigid end diaphragm (full-model support) | u_x=0, u_z=0, θ_y=0 |
/// | y=0 (θ=0) | Crown / longitudinal mid-plane symmetry | u_y=0, θ_x=0, θ_z=0 |
/// | x=L/2 | Longitudinal midspan (x-symmetry) | u_x=0, θ_y=0 |
/// | θ=40° | Free longitudinal edge | (none) |
///
/// The point of maximum deflection is the free-edge center: x=L/2, θ=40°.
/// The x=L/2 plane is a symmetry plane (u_x=0 antisymmetric, θ_y=0 symmetric)
/// but the vertical displacement u_z is FREE and takes its maximum value there.
///
/// # Smoke-test envelope
///
/// Bare MITC3 (4×4 quadrant) gives a downward vertical deflection of
/// **~0.215** at the free-edge longitudinal center, against the published
/// MacNeal-Harder (1985) reference **0.3024** (~1.4× under; flat-facet bubble
/// enrichment is mathematically inert, see the file header in
/// `shell_assembly.rs`).
///
/// This test asserts only sign / finiteness / order-of-magnitude — see the
/// pinched-cylinder smoke test above for the same rationale.
#[test]
fn scordelis_lo_roof_quadrant_smoke_test_vertical_deflection_is_finite_and_downward() {
    const R: f64 = 25.0;
    const L: f64 = 50.0;
    const T: f64 = 0.25;
    const NX: usize = 4; // angular (θ) divisions
    const NY: usize = 4; // axial (x) divisions
    const G: f64 = 90.0; // gravity load per unit area
    const MACNEAL_HARDER_REF: f64 = 0.3024;

    let mat = IsotropicElastic {
        youngs_modulus: 4.32e8,
        poisson_ratio: 0.0,
    };

    let (nodes, connectivity) = roof_quadrant_mesh(NX, NY);
    let n_nodes = nodes.len();

    // Build per-element stiffness via the production code path.
    let stiffness = build_shell_stiffnesses(&nodes, &connectivity, T, &mat);
    let elements = assembly_elements_for(&connectivity, &stiffness);

    // tol is chosen well within each mesh spacing (spacing ≈ L/2/NY ≈ 6.25 in x;
    // arc-length ≈ R·40°·π/180/NX ≈ 4.36 in θ-direction).
    let tol = 0.5_f64;
    let point_loads = roof_quadrant_gravity_loads(&nodes, &connectivity, G);
    let bcs = roof_quadrant_symmetry_bcs(&nodes, L, tol);

    let u = solve_shell_system(&elements, n_nodes, &bcs, &point_loads);

    // Free-edge longitudinal center: x=L/2, θ=40° → position (L/2, R·sin40°, R·cos40°).
    // This is the point of maximum vertical deflection in the doubly-supported roof.
    let theta_40 = 40.0_f64.to_radians();
    let target_x = L / 2.0;
    let target_y = R * theta_40.sin();
    let target_z = R * theta_40.cos();
    let free_edge_center = nodes
        .iter()
        .position(|n| {
            (n[0] - target_x).abs() < tol
                && (n[1] - target_y).abs() < 1.0
                && (n[2] - target_z).abs() < 1.0
        })
        .expect("free-edge center node (x=L/2, θ=40°) not found in mesh");

    // Gravity loads −z ⇒ u_z < 0.  Report downward deflection (positive).
    let vert_defl = -u[free_edge_center * 6 + 2];

    // Order-of-magnitude envelope around the bare-MITC3 output (~0.215) and
    // the published reference (0.3024). See pinched_cylinder rationale.
    //   floor = 1e-4 → ~2000× below the observed output
    //   ceil  = 5.0  → 16× above the published reference
    const SMOKE_FLOOR: f64 = 1.0e-4;
    const SMOKE_CEIL: f64 = 5.0;
    assert!(
        vert_defl.is_finite(),
        "Scordelis-Lo smoke test: vert_defl = {vert_defl} is not finite"
    );
    assert!(
        vert_defl > 0.0,
        "Scordelis-Lo smoke test: vert_defl = {vert_defl:.4e} \
         must be positive (downward) under gravity load; sign reversal \
         indicates a BC or load-direction bug"
    );
    assert!(
        vert_defl > SMOKE_FLOOR && vert_defl < SMOKE_CEIL,
        "Scordelis-Lo smoke test: vert_defl = {vert_defl:.4e} outside \
         envelope [{SMOKE_FLOOR:.0e}, {SMOKE_CEIL:.0e}]. Bare MITC3 4×4 \
         gives ~0.215; published MacNeal-Harder reference is \
         {MACNEAL_HARDER_REF:.4e}."
    );
}

// ─── task-3513: Scordelis-Lo validated benchmark (Bathe & Lee 2014 band) ─────

/// Scordelis-Lo roof 4×4 validated benchmark — Bathe & Lee (2014) published band.
///
/// # Purpose
///
/// This test verifies that the **full curved-shell accuracy stack** (degenerate
/// substrate 4068 + ANS-membrane 4069 + K_NB rotation-bubble 4065) delivers a
/// vertical deflection at the free-edge center within the published ~50%-of-reference
/// accuracy band from Bathe & Lee 2014 at the 4×4 coarse-mesh resolution.
///
/// # Published reference
///
/// MacNeal-Harder (1985) / Bathe-Lee (2014) reference free-edge deflection:
/// **0.3024** (downward vertical displacement at the longitudinal free-edge center
/// under self-weight gravity 90 per unit area).
///
/// The Bathe & Lee (2014) figure for the MITC3+ element at 4×4 is "~50% of reference"
/// at this mesh resolution.  The full deg+ANS+bubble stack (task 4065) reaches ratio
/// ~0.765 (measured directly; task 3513 plan), comfortably inside the published band.
///
/// # Accepted band
///
/// `[0.50·REF, 1.0·REF]` = `[0.1512, 0.3024]`:
/// - Floor 0.50·REF: encodes the published "~50% of reference at 4×4" deliverable;
///   the curved stack clears this by 1.53× margin.
/// - Ceiling 1.0·REF: "no overshoot" — the coarse-mesh degenerate element under-predicts
///   via residual faceting/lock, so overshoot of the reference is not expected.
///
/// # Not a flat-vs-curved discriminator
///
/// The flat-facet paths also land in this band (bare MITC3 ratio ~0.71, see the
/// smoke test; flat MITC3+ 0.739 against the stack's 0.765), so the band pins
/// absolute accuracy only and does not distinguish the curved stack from flat
/// MITC3+.
///
/// # Geometry and material
///
/// Same as the smoke test: R=25, L=50, θ∈[0°,40°], t=0.25, E=4.32e8, ν=0.0, g=90.
#[test]
fn scordelis_lo_roof_degenerate_stack_4x4_within_bathe_lee_2014_band() {
    const R: f64 = 25.0;
    const L: f64 = 50.0;
    const T: f64 = 0.25;
    const NX: usize = 4; // angular (θ) divisions
    const NY: usize = 4; // axial (x) divisions
    const G: f64 = 90.0; // gravity load per unit area

    /// MacNeal-Harder (1985) / Bathe & Lee (2014) reference free-edge deflection at 4×4.
    const MACNEAL_HARDER_REF: f64 = 0.3024;

    /// Lower bound: ~50% of reference (Bathe & Lee 2014 figure for MITC3+ at 4×4).
    const LOWER: f64 = 0.50 * MACNEAL_HARDER_REF;

    /// Upper bound: no overshoot of reference (coarse-mesh degenerate element
    /// under-predicts via residual faceting/lock).
    const UPPER: f64 = MACNEAL_HARDER_REF;

    let mat = IsotropicElastic {
        youngs_modulus: 4.32e8,
        poisson_ratio: 0.0,
    };

    let (nodes, connectivity) = roof_quadrant_mesh(NX, NY);
    let n_nodes = nodes.len();

    // Analytic per-node outward-radial directors: the roof's cylinder axis is x,
    // so the outward surface normal at (x, y, z) is (0, y, z) normalized.
    // This mirrors the pinched-cylinder analytic-director stand-in normalize3([x, y, 0])
    // (axis z), axis-swapped for the roof's x-axis.
    let directors: Vec<[f64; 3]> = nodes.iter().map(|n| normalize3([0.0, n[1], n[2]])).collect();

    // Full curved-shell stack: degenerate substrate (4068) + ANS-membrane (4069)
    // + K_NB rotation-bubble (4065).  Yields ratio ~0.7646 (measured), inside
    // [0.1512, 0.3024] with 1.53× margin above the floor and 1.31× below the ceiling.
    let stiffness =
        build_shell_stiffnesses_degenerate_ans_bubble(&nodes, &connectivity, &directors, T, &mat);
    let elements = assembly_elements_for(&connectivity, &stiffness);

    let tol = 0.5_f64;
    let point_loads = roof_quadrant_gravity_loads(&nodes, &connectivity, G);
    let bcs = roof_quadrant_symmetry_bcs(&nodes, L, tol);

    let u = solve_shell_system(&elements, n_nodes, &bcs, &point_loads);

    // Free-edge longitudinal center: x=L/2, θ=40° → (L/2, R·sin40°, R·cos40°).
    // tol (0.5) is applied uniformly to all three axes.  The minimum angular
    // inter-node spacing at 4×4 is ~3.3 in y and ~2.8 in z — ≥5.6× safety
    // margin over tol.  The uniqueness assert below fires loudly if a future
    // mesh refinement ever makes the match ambiguous.
    let theta_40 = 40.0_f64.to_radians();
    let target_x = L / 2.0;
    let target_y = R * theta_40.sin();
    let target_z = R * theta_40.cos();
    let free_edge_center = {
        let hits: Vec<usize> = nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                ((n[0] - target_x).abs() < tol
                    && (n[1] - target_y).abs() < tol
                    && (n[2] - target_z).abs() < tol)
                    .then_some(i)
            })
            .collect();
        assert_eq!(
            hits.len(),
            1,
            "expected exactly one free-edge center node (x=L/2, θ=40°) within \
             tol={tol:.2} of ({target_x:.2}, {target_y:.4}, {target_z:.4}); \
             found {} — mesh refinement may require a tighter or axis-specific tolerance",
            hits.len()
        );
        hits[0]
    };

    // Gravity loads −z ⇒ u_z < 0.  Report downward deflection (positive).
    let vert_defl = -u[free_edge_center * 6 + 2];

    assert!(
        vert_defl.is_finite(),
        "Scordelis-Lo Bathe & Lee 2014 band test: vert_defl = {vert_defl} is not finite"
    );
    assert!(
        vert_defl > 0.0,
        "Scordelis-Lo Bathe & Lee 2014 band test: vert_defl = {vert_defl:.4e} must be \
         positive (downward) under gravity load; sign reversal indicates a BC / load / \
         director bug"
    );
    assert!(
        (LOWER..=UPPER).contains(&vert_defl),
        "Scordelis-Lo Bathe & Lee 2014 band test: vert_defl = {vert_defl:.4e} outside \
         [{LOWER:.4e}, {UPPER:.4e}].  Published MacNeal-Harder reference = {MACNEAL_HARDER_REF:.4}; \
         Bathe & Lee (2014) figure: ~50% of reference at 4×4 mesh.  The full \
         deg+ANS+bubble curved stack (tasks 4068/4069/4065) is expected to clear the \
         >= 0.50·REF floor."
    );
}

// ─── step-7: hemisphere with point loads (MacNeal-Harder §3.5) ──────────────

/// Hemisphere-with-point-loads smoke test — geometry from MacNeal-Harder
/// (1985) §3.5.
///
/// **NOT a validated benchmark** — see file-level docs. Asserts only that
/// the response is finite, signed, and within a wide order-of-magnitude
/// band; bare MITC3 under-predicts the published reference by ~20× (flat
/// facets on this very thin shell, R/t=250).
///
/// A hemispherical shell (R=10, t=0.04, E=6.825×10⁷, ν=0.3) with an 18°
/// polar cut-out, loaded by alternating ±P=±2 point loads along the x and y
/// axes at the equator.
///
/// # Quadrant model: φ ∈ [18°,90°], θ ∈ [0°,90°]
///
/// Two symmetry planes eliminate 3/4 of the geometry:
///
/// | Plane | Physical role | Constrained DOFs |
/// |-------|---------------|-----------------|
/// | x=0 (θ=90°) | x-mirror symmetry | u_x=0, θ_y=0, θ_z=0 |
/// | y=0 (θ=0°)  | y-mirror symmetry | u_y=0, θ_x=0, θ_z=0 |
///
/// The 18° polar cut-out edge and the equator edge (φ=90°) are both free.
///
/// # Loading
///
/// Full model: alternating ±P=±2 radial loads at the four equator points
/// (R,0,0), (0,R,0), (−R,0,0), (0,−R,0). Each point lies on a symmetry plane of
/// the quadrant, so the quadrant carries P/2 = 1 at each of its two load
/// points: +1 F_x at (R,0,0) (outward) and −1 F_y at (0,R,0) (inward, the
/// alternating sign). [`hemisphere_quadrant_loads`] builds that pair.
///
/// # Smoke-test envelope
///
/// Bare MITC3 (4×4 quadrant) gives an outward radial displacement of
/// **4.7231×10⁻³** at the loaded equator corner (ratio 0.050), against the
/// published MacNeal-Harder (1985) reference **0.0940** (~20× under; flat-facet
/// bubble enrichment is mathematically inert, see the file header in
/// `shell_assembly.rs`). Flat MITC3+ reads 0.676 of the reference on the same
/// mesh.
///
/// This test asserts only sign / finiteness / order-of-magnitude — see the
/// pinched-cylinder smoke test for the same rationale.
#[test]
fn hemisphere_with_point_loads_smoke_test_radial_displacement_is_finite_and_outward() {
    let bench = hemisphere_benchmark(4);

    // Build per-element stiffness via the production code path.
    let stiffness = build_shell_stiffnesses(
        &bench.nodes,
        &bench.connectivity,
        bench.thickness,
        &bench.material,
    );

    // Radial displacement at (R, 0, 0): the radial direction is +x at this
    // equator point, so the radial displacement = u_x (positive = outward).
    let radial_disp = bench.response(&stiffness);

    // Order-of-magnitude envelope around the bare-MITC3 output (~4.72e-3) and
    // the published reference (0.0940), wide enough to absorb a change of
    // element formulation.
    //   floor = 1e-7 → ~47000× below the observed output
    //   ceil  = 1.0  → ~10.6× above the published reference
    const SMOKE_FLOOR: f64 = 1.0e-7;
    const SMOKE_CEIL: f64 = 1.0;
    assert!(
        radial_disp.is_finite(),
        "hemisphere smoke test: radial_disp = {radial_disp} is not finite"
    );
    assert!(
        radial_disp > 0.0,
        "hemisphere smoke test: radial_disp = {radial_disp:.4e} \
         must be positive (outward) under +F_x load; sign reversal \
         indicates a BC or load-direction bug"
    );
    assert!(
        radial_disp > SMOKE_FLOOR && radial_disp < SMOKE_CEIL,
        "hemisphere smoke test: radial_disp = {radial_disp:.4e} outside \
         envelope [{SMOKE_FLOOR:.0e}, {SMOKE_CEIL:.0e}]. Bare MITC3 4×4 \
         gives ~4.72e-3; published MacNeal-Harder reference is \
         {:.4e}.",
        bench.reference
    );
}

/// **Reference-anchored hemisphere band.** Flat MITC3+ on the 8×8 hemisphere
/// quadrant lands within `[0.85, 1.05]` of the MacNeal-Harder reference 0.0940.
///
/// Unlike the smoke tests, which only pin an order-of-magnitude envelope around
/// whatever the element happened to produce, this band is anchored to the
/// published value: it fails when the benchmark MODEL is wrong (a mis-stated
/// load or BC set cannot land inside it) as well as when the element is.
///
/// # Achievability basis
///
/// Measured under the correct two-point quarter-model load (P/2 at both
/// symmetry-plane load points), flat MITC3+ reads 0.676 (4×4), 0.9394 (8×8) and
/// 0.9763 (16×16) of the reference, converging from below, so the 8×8 value sits
/// inside the band with margin on both sides.
#[test]
fn hemisphere_flat_mitc3_plus_8x8_lands_within_the_macneal_harder_band() {
    let bench = hemisphere_benchmark(8);
    let ratio = bench.flat_mitc3_plus_ratio();
    assert!(
        ratio.is_finite() && (0.85..=1.05).contains(&ratio),
        "flat MITC3+ hemisphere 8×8 radial displacement is {ratio:.4}× the MacNeal-Harder \
         reference {:.4e}, outside [0.85, 1.05]",
        bench.reference
    );
}

/// **Routing-decision evidence (task 9567).** On the curved benchmarks the
/// full curved stack — degenerate substrate + ANS membrane + rotation bubble,
/// [`shell_element_stiffness_degenerate_ans_bubble`] — is never meaningfully more
/// accurate than the flat-facet MITC3+ element
/// [`shell_element_stiffness_mitc3_plus`], on the identical mesh, BCs, loads and
/// (for the stack) analytic directors.
///
/// This is a tripwire on the measured evidence behind the shells PRD's
/// 2026-12-02 routing decision: curved bodies route to flat MITC3+, the element
/// `solve_flat_plate_shell` already uses, and the degenerate stack gets no
/// production route. A red here does NOT mean the curved stack regressed; it
/// means that evidence has changed (for example a drilling stabilization that
/// makes the stack more accurate). Re-measure, then revisit that decision and
/// decision gate #4136 rather than undoing the improvement. See the
/// `docs/prds/v0_4/structural-analysis-shells.md` §Updates bullet dated
/// 2026-12-02 (task 9567) for the full measurement and the decision.
///
/// # Measured `response / reference` ratios (flat MITC3+ / curved stack)
///
/// | Benchmark          | 4×4              | 8×8              |
/// |--------------------|------------------|------------------|
/// | pinched cylinder   | 0.2848 / 0.2701  | 0.6592 / 0.5667  |
/// | hemisphere         | 0.6759 / 0.3884  | 0.9394 / 0.9255  |
/// | Scordelis-Lo roof  | 0.7386 / 0.7646  | 0.8818 / 0.8819  |
///
/// # What is asserted
///
/// - pinched cylinder and hemisphere: flat MITC3+ is strictly closer to the
///   reference than the stack, `|ratio_flat − 1| < |ratio_stack − 1|`, at 4×4
///   and 8×8 (the stack is stiffer there);
/// - Scordelis-Lo roof: the two agree to within 0.05. The stack is not
///   asserted to be the less accurate of the two there: it reads 0.7646 against
///   flat MITC3+'s 0.7386 at 4×4.
///
/// On a flat facet the stack equals flat MITC3+ (pinned at element level by
/// `degenerate_flat_reduces_to_mitc3_plus_on_any_flat_triangle` in
/// `shell_assembly.rs`), so one element serves flat and curved bodies.
///
/// The twisted beam is excluded on purpose: its ordering between the two is
/// contaminated by an unstabilized drilling rotation on non-planar meshes (see
/// the PRD bullet), so it says nothing about curvature handling.
#[test]
fn curved_stack_is_never_meaningfully_more_accurate_than_flat_mitc3_plus_on_curved_benchmarks() {
    for n in [4_usize, 8] {
        for (name, bench) in [
            ("pinched cylinder", pinched_cylinder_benchmark(n)),
            ("hemisphere", hemisphere_benchmark(n)),
        ] {
            let flat = bench.flat_mitc3_plus_ratio();
            let stack = bench.curved_stack_ratio();
            assert!(
                (flat - 1.0).abs() < (stack - 1.0).abs(),
                "{name} {n}×{n}: flat MITC3+ ratio {flat:.4} is no longer strictly closer to 1 \
                 than the curved stack's {stack:.4}. The measured evidence for the shells PRD \
                 2026-12-02 routing decision has changed: re-measure and revisit that decision \
                 (and #4136); this is not a regression in the curved stack"
            );
        }

        let roof = scordelis_lo_benchmark(n);
        let flat = roof.flat_mitc3_plus_ratio();
        let stack = roof.curved_stack_ratio();
        assert!(
            (flat - stack).abs() < 0.05,
            "Scordelis-Lo {n}×{n}: flat MITC3+ ratio {flat:.4} and curved stack ratio \
             {stack:.4} no longer agree within 0.05. The measured evidence for the shells PRD \
             2026-12-02 routing decision has changed: re-measure and revisit that decision \
             (and #4136); this is not a regression in the curved stack"
        );
    }
}

// ─── step-9: twisted beam (MacNeal-Harder §3.6) ──────────────────────────────

/// MacNeal-Harder (1985) twisted-beam tip deflection for the load these tests
/// apply. F_y is normal to the root section but lies in the plane of the tip
/// section, which is MacNeal-Harder's tip in-plane case (5.424×10⁻³), not the
/// out-of-plane 1.754×10⁻³. Beam-theory cross-check:
/// (L³/E)·[0.268/I_weak + 0.065/I_strong] = 5.43×10⁻³.
const TWISTED_BEAM_F_Y_TIP_REF: f64 = 5.424e-3;

/// Twisted cantilever beam smoke test — geometry from MacNeal-Harder
/// (1985) §3.6.
///
/// **NOT a validated benchmark** — see file-level docs. Asserts only that
/// the response is finite, signed, and within a wide order-of-magnitude
/// band; the absolute band lives in
/// `twisted_beam_flat_shell_tip_deflection_within_10_percent_of_reference`.
///
/// A flat strip twisted uniformly 90° about its long axis from root to tip,
/// clamped at the root and loaded by a transverse point load at the tip.
/// Parameters: L=12, w=1.1, t=0.32, E=29×10⁶, ν=0.22.
///
/// # Geometry
///
/// The mid-surface is a helicoid:
/// - Root (z=0): cross-section along +x, mid-surface in the xz-plane.
/// - Tip (z=L): cross-section along +y (rotated 90°), mid-surface in the yz-plane.
/// - Twist angle: α(z) = (π/2) · z/L.
/// - Node position: `(s·cos α, s·sin α, z)` where s ∈ [−w/2, +w/2].
///
/// # Load case: F_y tip load (MacNeal-Harder reference = 5.424×10⁻³)
///
/// F_y is normal to the root section (mid-surface in the xz-plane) and lies in
/// the plane of the tip section (mid-surface in the yz-plane): MacNeal-Harder's
/// tip in-plane case, see [`TWISTED_BEAM_F_Y_TIP_REF`]. Applying F_y = 1.0 at
/// the tip (distributed equally among the ny+1 tip nodes) produces a bending +
/// twisting response.
///
/// The measurement: u_y at the tip centroid (s=0, z=L) → node at (0,0,L).
///
/// # Smoke-test envelope
///
/// Bare MITC3 on the 12×2 mesh gives **~5.7×10⁻³** (+5% of the reference).
/// This test asserts only sign / finiteness / order-of-magnitude — see the
/// pinched-cylinder smoke test for the same rationale.
#[test]
fn twisted_beam_tip_f_y_in_plane_load_smoke_test_displacement_is_finite_and_signed() {
    const L: f64 = 12.0;
    const NZ: usize = 12; // segments along z
    const NY: usize = 2; // strips across width

    let mat = IsotropicElastic {
        youngs_modulus: 29.0e6,
        poisson_ratio: 0.22,
    };
    let thickness = 0.32;

    let (nodes, connectivity) = twisted_beam_mesh(NZ, NY);
    let n_nodes = nodes.len();

    // Build per-element stiffness via the production code path.
    let stiffness = build_shell_stiffnesses(&nodes, &connectivity, thickness, &mat);
    let elements = assembly_elements_for(&connectivity, &stiffness);

    // BCs: fully clamp every z=0 node (all 6 DOFs = 0).
    // z-spacing = L/NZ = 1.0; tol = 0.1 is safely inside the first strip.
    let tol = 0.1_f64;
    let mut bcs: Vec<DirichletBc> = Vec::new();

    for (node, n) in nodes.iter().enumerate() {
        if n[2].abs() < tol {
            // Root (z=0): clamp all 6 DOFs.
            for dof_idx in 0..6_usize {
                bcs.push(DirichletBc {
                    dof: node * 6 + dof_idx,
                    value: 0.0,
                });
            }
        }
    }

    // Load: F_y = 1.0 distributed equally among the NY+1 tip nodes.
    // Each tip node receives F_y = 1.0 / (NY+1). F_y is normal to the root
    // section and in the plane of the tip section (TWISTED_BEAM_F_Y_TIP_REF).
    let tip_f = 1.0 / (NY + 1) as f64;
    let mut point_loads: Vec<(usize, f64)> = Vec::new();
    for (node, n) in nodes.iter().enumerate() {
        if (n[2] - L).abs() < tol {
            point_loads.push((node * 6 + 1, tip_f)); // F_y at each tip node
        }
    }

    let u = solve_shell_system(&elements, n_nodes, &bcs, &point_loads);

    // Tip centroid: node at (0, 0, L) — s=0 (centroid), z=L.
    // At z=L (α=90°): position = (s·cos 90°, s·sin 90°, L) = (0, 0, L) for s=0.
    let centroid_node = nodes
        .iter()
        .position(|n| (n[2] - L).abs() < tol && n[0].abs() < tol && n[1].abs() < tol)
        .expect("tip centroid node (0, 0, L) not found in twisted-beam mesh");

    // u_y at the tip centroid, measured along the F_y load (MacNeal-Harder's
    // tip in-plane case, TWISTED_BEAM_F_Y_TIP_REF).
    let tip_defl = u[centroid_node * 6 + 1];

    // Order-of-magnitude envelope around the reference (5.424e-3):
    //   floor = 1e-5 → ~540× below it
    //   ceil  = 1e-1 → ~18× above it
    const SMOKE_FLOOR: f64 = 1.0e-5;
    const SMOKE_CEIL: f64 = 1.0e-1;
    assert!(
        tip_defl.is_finite(),
        "twisted beam smoke test: tip_defl = {tip_defl} is not finite"
    );
    assert!(
        tip_defl > 0.0,
        "twisted beam smoke test: tip_defl = {tip_defl:.4e} \
         must be positive (in +F_y direction) under +F_y tip load; \
         sign reversal indicates a BC or load-direction bug"
    );
    assert!(
        tip_defl > SMOKE_FLOOR && tip_defl < SMOKE_CEIL,
        "twisted beam smoke test: tip_defl = {tip_defl:.4e} outside \
         envelope [{SMOKE_FLOOR:.0e}, {SMOKE_CEIL:.0e}]. Bare MITC3 12×2 \
         gives ~5.7e-3; MacNeal-Harder reference is \
         {TWISTED_BEAM_F_Y_TIP_REF:.4e}."
    );
}

/// Twisted cantilever (MacNeal-Harder §3.6) under the F_y tip load: bare MITC3
/// and flat MITC3+ each land within ±10% of [`TWISTED_BEAM_F_Y_TIP_REF`] on the
/// identical 12×2 mesh / BCs / loads. Measured: bare 5.718e-3 (+5.4%), MITC3+
/// 5.738e-3 (+5.8%). No ordering between the two kernels is claimed.
///
/// The 12×2 value is not mesh-converged: both flat kernels read about 1.27× the
/// reference at 24×4 and about 2.07× at 48×8 (suspected drilling sensitivity; see
/// the shells PRD's 2026-12 §Updates bullet).
#[test]
fn twisted_beam_flat_shell_tip_deflection_within_10_percent_of_reference() {
    const L: f64 = 12.0;
    const NZ: usize = 12;
    const NY: usize = 2;

    let mat = IsotropicElastic {
        youngs_modulus: 29.0e6,
        poisson_ratio: 0.22,
    };
    let thickness = 0.32;

    let (nodes, connectivity) = twisted_beam_mesh(NZ, NY);
    let n_nodes = nodes.len();
    let tol = 0.1_f64;

    // BCs: fully clamp every z=0 root node (all 6 DOFs = 0).
    let mut bcs: Vec<DirichletBc> = Vec::new();
    for (node, n) in nodes.iter().enumerate() {
        if n[2].abs() < tol {
            for dof_idx in 0..6_usize {
                bcs.push(DirichletBc {
                    dof: node * 6 + dof_idx,
                    value: 0.0,
                });
            }
        }
    }

    // Load: F_y = 1.0 distributed equally among the NY+1 tip nodes.
    let tip_f = 1.0 / (NY + 1) as f64;
    let mut point_loads: Vec<(usize, f64)> = Vec::new();
    for (node, n) in nodes.iter().enumerate() {
        if (n[2] - L).abs() < tol {
            point_loads.push((node * 6 + 1, tip_f));
        }
    }

    let centroid_node = nodes
        .iter()
        .position(|n| (n[2] - L).abs() < tol && n[0].abs() < tol && n[1].abs() < tol)
        .expect("tip centroid node (0, 0, L) not found in twisted-beam mesh");

    for (kernel, stiffness) in [
        (
            "bare MITC3",
            build_shell_stiffnesses(&nodes, &connectivity, thickness, &mat),
        ),
        (
            "MITC3+",
            build_shell_stiffnesses_mitc3_plus(&nodes, &connectivity, thickness, &mat),
        ),
    ] {
        let elements = assembly_elements_for(&connectivity, &stiffness);
        let u = solve_shell_system(&elements, n_nodes, &bcs, &point_loads);
        let tip = u[centroid_node * 6 + 1];
        let ratio = tip / TWISTED_BEAM_F_Y_TIP_REF;
        assert!(
            tip.is_finite() && (0.9..=1.1).contains(&ratio),
            "{kernel} twisted-beam tip u_y = {tip:.6e} is {ratio:.4}× the MacNeal-Harder \
             reference {TWISTED_BEAM_F_Y_TIP_REF:.4e}, outside [0.9, 1.1]"
        );
    }
}

/// Every three-node shell kernel converges to the MacNeal-Harder twisted-beam
/// reference under refinement (12×2 → 24×4 → 48×8): every ratio is finite, no
/// refinement step moves the response more than 0.01 further from the
/// reference, and the 48×8 ratio is within 0.05 of it.
///
/// Reproducer for defect `followup:9567:0d22133184fffecd`. Before the kernels
/// carried facet-normal drilling stabilization, the twisted beam's near-parallel
/// adjacent facet normals left a near-zero-energy drilling mode: bare MITC3 read
/// 1.054 → 1.273 → 2.065 and flat MITC3+ 1.058 → 1.275 → 2.068 (drifting away
/// from the reference), and the degenerate family was singular at 48×8 (−0.005 /
/// 0.006 / −0.001).
#[test]
fn twisted_beam_converges_to_the_reference_under_refinement_for_every_shell_kernel() {
    const MESHES: [(usize, usize); 3] = [(12, 2), (24, 4), (48, 8)];
    const REFINEMENT_SLACK: f64 = 0.01;
    const FINEST_BAND: f64 = 0.05;

    let per_mesh: Vec<[(&'static str, f64); 5]> = MESHES
        .iter()
        .map(|&(nz, ny)| twisted_beam_benchmark(nz, ny).every_kernel_ratio())
        .collect();

    for kernel in 0..5 {
        let name = per_mesh[0][kernel].0;
        let ratios: Vec<f64> = per_mesh.iter().map(|row| row[kernel].1).collect();
        let summary = format!(
            "{name} twisted-beam ratios at 12×2 / 24×4 / 48×8: {:.4} / {:.4} / {:.4}",
            ratios[0], ratios[1], ratios[2]
        );
        assert!(
            ratios.iter().all(|r| r.is_finite()),
            "{summary}: a ratio is not finite"
        );
        for step in ratios.windows(2) {
            assert!(
                (step[1] - 1.0).abs() <= (step[0] - 1.0).abs() + REFINEMENT_SLACK,
                "{summary}: refinement moved the response from {:.4} to {:.4}, more than \
                 {REFINEMENT_SLACK} further from the reference",
                step[0],
                step[1]
            );
        }
        let finest = ratios[2];
        assert!(
            (finest - 1.0).abs() <= FINEST_BAND,
            "{summary}: the 48×8 ratio {finest:.4} is more than {FINEST_BAND} from the reference"
        );
    }
}

// ─── step-11: locking detection ──────────────────────────────────────────────

/// MITC3 shear-locking detection test for the pinched cylinder.
///
/// # What this test checks
///
/// For a thin pinched cylinder under a fixed radial load P, a **locking-free**
/// element produces a displacement `u_r(t)` that scales so that the normalized
/// quantity `n(t) = u_r · E · t / P` remains **bounded above a positive floor**
/// as thickness `t` decreases. A **locking** element collapses `n(t) → 0` as
/// `t → 0`, because spurious stiffness blocks the inextensional bending mode.
///
/// Three thicknesses spanning two decades (`t ∈ {1.0, 0.1, 0.01}`, with
/// `R=1, L=2, E=1, ν=0.3, P=1`) test whether MITC3 maintains a non-trivial
/// bending response across the thin-shell range.
///
/// # Why MITC3 passes this test (assumed-strain decoupling)
///
/// MITC3's assumed-strain MITC technique interpolates the transverse-shear
/// strains at the mid-side tying points and evaluates them with reduced
/// integration. This decouples the bending/transverse-shear coupling that
/// makes naive Reissner-Mindlin elements lock as t → 0 (the "parasitic
/// transverse shear" mechanism identified by Hughes & Cohen 1978). As a result:
///
/// - MITC3 successfully transitions from membrane-dominated response (thick
///   shell, t ≈ R) to bending-dominated response (thin shell, t ≪ R).
/// - n(t) **increases** as t decreases: at t=1 (R/t=1, membrane regime)
///   n ≈ 1.67; at t=0.01 (R/t=100, bending regime) n ≈ 22.7.
/// - The bending-dominated scaling u_r ~ P/(E·t³)·R² yields n ~ R²/t², so
///   the factor ~13.6 increase in n from t=1.0 to t=0.01 is physically correct.
///
/// # Observed n(t) values at this mesh (4×4 octant)
///
/// | Thickness t | R/t | n(t) = u_r·E·t/P | Regime           |
/// |-------------|-----|------------------|------------------|
/// | 1.0         |   1 | 1.6709           | thick/membrane   |
/// | 0.1         |  10 | 7.4138           | transitional     |
/// | 0.01        | 100 | 22.6717          | thin/bending     |
/// | ratio [2]/[0] | — | 13.57            | INCREASING (✓)   |
///
/// A naive Reissner-Mindlin element would show ratio → 0 (collapsed), not 13.57.
///
/// # Regression bounds (pure pins; margins 1.24×–1.81×) — esc-3034-168
///
/// The bounds below are **pure regression constants** (see table above), not
/// derived from any analytical reference; the margins to the observed values
/// are listed below. They stay tight enough to catch a ≥1.24× regression while tolerating minor
/// mesh/solver drift.
///
/// | Bound        | Value | Observed     | Margin |
/// |--------------|-------|--------------|--------|
/// | n floor      |  1.35 | min =  1.671 | 1.24×  |
/// | n ceiling    | 41.0  | max = 22.67  | 1.81×  |
/// | ratio floor  |  8.9  | 13.57        | 1.52×  |
///
/// Cross-reference: reviewer escalation `esc-3034-168`.
#[test]
fn mitc3_thin_shell_pinched_cylinder_does_not_lock_under_decreasing_thickness() {
    // Dimensionless cylinder octant (R=1, L=2 → L/2=1 half-length).
    const R: f64 = 1.0;
    const L: f64 = 2.0;
    const NX: usize = 4; // θ-direction divisions
    const NY: usize = 4; // z-direction divisions
    const P: f64 = 1.0; // total radial load

    let (nodes, connectivity) = cylinder_octant_mesh(NX, NY, R, L);
    let n_nodes = nodes.len();

    // Build Dirichlet BCs (same logic as the pinched-cylinder smoke test).
    // These are fixed for all thickness values — only stiffness changes with t.
    // Full BC rationale lives in `pinched_cylinder_octant_symmetry_bcs`.
    let tol = 0.1_f64; // safe well inside mesh spacing (~R·π/2/NX ≈ 0.39 arc)
    let bcs = pinched_cylinder_octant_symmetry_bcs(&nodes, L, tol);

    // Load node: corner at (0, R, 0) — θ=π/2, z=0.
    let load_node = nodes
        .iter()
        .position(|n| n[0].abs() < tol && (n[1] - R).abs() < tol && n[2].abs() < tol)
        .expect("load node (0, R, 0) not found");
    let point_loads = vec![(load_node * 6 + 1, -P / 4.0)]; // F_y = -P/4 (radially inward)

    // Loop over three thicknesses spanning two decades.
    let thicknesses = [1.0_f64, 0.1, 0.01];
    let mat_e = 1.0_f64;

    let mut n_vals = [0.0_f64; 3];
    for (idx, &t) in thicknesses.iter().enumerate() {
        let mat = IsotropicElastic {
            youngs_modulus: mat_e,
            poisson_ratio: 0.3,
        };

        let stiffness = build_shell_stiffnesses(&nodes, &connectivity, t, &mat);
        let elements = assembly_elements_for(&connectivity, &stiffness);

        let u = solve_shell_system(&elements, n_nodes, &bcs, &point_loads);
        let u_r = -u[load_node * 6 + 1]; // radial inward displacement (positive)
        n_vals[idx] = u_r * mat_e * t / P; // normalized dimensionless response
    }

    // ── Assertions (pure regression bounds, margins 1.24×–1.81×) ────────────────
    //
    // Observed values (4×4 octant, R=1, L=2, E=1, ν=0.3, P=1):
    //   n(t=1.0)  = 1.6709 →  floor=1.35 gives 1.24× margin below observed min
    //   n(t=0.1)  = 7.4138
    //   n(t=0.01) = 22.6717 → ceiling=41 gives 1.81× margin above observed max
    //   ratio     = 13.57  →  ratio_floor=8.9 gives 1.52× margin
    //
    // These are pure regression pins (not derived from any analytical reference).
    // See doc-comment section "Regression bounds (pure pins; margins 1.24×–1.81×)".
    for (idx, &t) in thicknesses.iter().enumerate() {
        let n = n_vals[idx];
        assert!(
            n > 1.35,
            "locking floor violated at t={t}: n(t)={n:.4e} < floor=1.35 \
             (regression bound: 1.24× below observed MITC3 minimum 1.6709 at t=1.0; \
             esc-3034-168). A naive Reissner-Mindlin element collapses n→0 at thin t."
        );
        assert!(
            n < 41.0,
            "locking ceiling violated at t={t}: n(t)={n:.4e} > ceiling=41.0 \
             (regression bound: 1.81× above observed MITC3 maximum 22.6717 at t=0.01; \
             esc-3034-168). Indicates NaN, runaway, or a sign error in the assembly."
        );
    }
    // Ratio assertion: n(thin)/n(thick) must stay above 8.9.
    //
    // Physically: MITC3 transitions from membrane-dominated (n≈1.67 at t=1.0) to
    // bending-dominated (n≈22.7 at t=0.01) response — n INCREASES with thinner
    // shells. A locking element produces n(thin) < n(thick), making ratio < 1.
    // Observed ratio = 13.57; floor=8.9 is a 1.52× regression bound (esc-3034-168).
    let ratio = n_vals[2] / n_vals[0]; // n(t=0.01) / n(t=1.0)
    assert!(
        ratio > 8.9,
        "locking detected: n(0.01)/n(1.0) = {ratio:.4e} < floor=8.9 \
         (regression bound: 1.52× below observed ratio 13.57; esc-3034-168). \
         MITC3 should increase n as shell thins; ratio < 1 indicates spurious \
         stiffness blocking the bending-dominated response. \
         Observed: t=1.0→{:.4e}, t=0.1→{:.4e}, t=0.01→{:.4e}",
        n_vals[0],
        n_vals[1],
        n_vals[2],
    );
}

// ─── step-1: sanity check ────────────────────────────────────────────────────

/// Sanity check for the end-to-end shell pipeline, run with and without
/// drilling pins.
///
/// A 2-element flat unit-square cantilever clamped at x=0 with a transverse
/// (+z) tip point load at the free edge (x=1) must develop a positive
/// transverse displacement at each free-edge node, for both bare MITC3 and
/// flat MITC3+.
///
/// Each kernel is solved twice: once with θ_z pinned at the free nodes, and
/// once with no θ_z pin. On a flat patch the facet-normal drilling
/// stabilization couples θ_z only to the in-plane displacements (u_x, u_y), and
/// the transverse block (u_z, θ_x, θ_y) does not see the drilling DOFs, so the
/// unpinned system is solvable and its u_z equals the pinned one.
///
/// Mesh layout (XY plane):
/// ```text
///   2---3
///   |\ |
///   | \|
///   0---1
/// ```
/// - Nodes: 0:(0,0,0), 1:(1,0,0), 2:(0,1,0), 3:(1,1,0)
/// - Elements: [0,1,3] and [0,3,2]
/// - BCs: clamp nodes 0 and 2 (x=0 edge), all 6 DOFs fixed; optionally θ_z at
///   nodes 1 and 3
/// - Load: Fz = 1 at nodes 1 and 3 (x=1 edge)
#[test]
fn flat_plate_cantilever_displaces_in_load_direction_with_or_without_drilling_pins() {
    let nodes: Vec<[f64; 3]> = vec![
        [0.0, 0.0, 0.0], // node 0 — clamped
        [1.0, 0.0, 0.0], // node 1 — free, loaded
        [0.0, 1.0, 0.0], // node 2 — clamped
        [1.0, 1.0, 0.0], // node 3 — free, loaded
    ];
    let connectivity: Vec<[usize; 3]> = vec![[0, 1, 3], [0, 3, 2]];
    let mat = IsotropicElastic {
        youngs_modulus: 1e6,
        poisson_ratio: 0.3,
    };
    let thickness = 0.1;
    let n_nodes = nodes.len();
    const FREE_NODES: [usize; 2] = [1, 3];

    // BCs: clamp nodes 0 and 2 (x=0 edge), all 6 DOFs = 0.
    let clamp: Vec<DirichletBc> = [0_usize, 2]
        .iter()
        .flat_map(|&node| {
            (0..6_usize).map(move |d| DirichletBc {
                dof: node * 6 + d,
                value: 0.0,
            })
        })
        .collect();
    // The same clamp plus θ_z (the drilling rotation about the shared +z
    // normal) pinned at the free nodes.
    let mut clamp_and_drilling_pins = clamp.clone();
    clamp_and_drilling_pins.extend(FREE_NODES.map(|node| DirichletBc {
        dof: node * 6 + 5,
        value: 0.0,
    }));

    // Load: transverse (+z) unit load at free-edge nodes 1 and 3.
    let point_loads: Vec<(usize, f64)> =
        FREE_NODES.iter().map(|&node| (node * 6 + 2, 1.0)).collect();

    for (kernel, stiffness) in [
        (
            "bare MITC3",
            build_shell_stiffnesses(&nodes, &connectivity, thickness, &mat),
        ),
        (
            "MITC3+",
            build_shell_stiffnesses_mitc3_plus(&nodes, &connectivity, thickness, &mat),
        ),
    ] {
        let elements = assembly_elements_for(&connectivity, &stiffness);
        let pinned = solve_shell_system(&elements, n_nodes, &clamp_and_drilling_pins, &point_loads);
        let unpinned = solve_shell_system(&elements, n_nodes, &clamp, &point_loads);

        for node in FREE_NODES {
            let u_z_pinned = pinned[node * 6 + 2];
            let u_z_unpinned = unpinned[node * 6 + 2];
            for (case, u_z) in [("θ_z pinned", u_z_pinned), ("θ_z free", u_z_unpinned)] {
                assert!(
                    u_z.is_finite() && u_z > 0.0,
                    "{kernel}, {case}: node {node} z-displacement must be finite and positive \
                     under +z load (got {u_z})"
                );
            }
            assert!(
                (u_z_unpinned - u_z_pinned).abs() <= 1e-9 * u_z_pinned.abs(),
                "{kernel}: node {node} u_z with θ_z free ({u_z_unpinned:.12e}) differs from \
                 u_z with θ_z pinned ({u_z_pinned:.12e}); on a flat patch the transverse \
                 response must not depend on the drilling DOFs"
            );
        }
    }
}

// Note: the four MacNeal-Harder smoke tests + the locking-detection test +
// the flat-plate sanity test all call `shell_element_stiffness` directly
// (no test-local drilling penalty). That closes the integration-coverage
// gap raised in review escalation `esc-3034-165`: the curved benchmarks'
// symmetry-plane BCs already pin enough θ_z DOFs that the local drilling
// kernel of MITC3 is fully constrained, and the flat-plate test pins θ_z
// at its free nodes for the same reason. No production-singularity canary
// is needed because no production singularity manifests under these
// configurations. If a future test exercises a configuration where a
// drilling kernel survives (e.g. a flat patch loaded with no θ_z BCs),
// it will fail with NaN — that natural failure mode is the canary.

// ─── unit test: pinched_cylinder_octant_symmetry_bcs helper ─────────────────

/// Unit test for `pinched_cylinder_octant_symmetry_bcs` on a hand-built
/// six-node mesh.
///
/// Uses hand-crafted nodes (the four corners of a 1/8 octant with R=1, L=2,
/// plus one mid-arc node on the z=0 plane and one on the diaphragm) to verify
/// the **exact** set of (node, DOF) pairs returned, independent of
/// `cylinder_octant_mesh`. This gives the helper its own coverage so that a
/// future edit cannot silently inflate `n(t)` in the locking test by dropping a
/// BC.
///
/// The mid-arc nodes carry the two rules the corners cannot exercise: the
/// MacNeal-Harder rigid diaphragm pins the IN-PLANE translations (u_x, u_y) of
/// every diaphragm node and leaves the axial u_z free, and the z=0 mirror pins
/// θ_x and θ_y at EVERY z=0 node (mirror symmetry of the rotation
/// pseudo-vector), not only at the axis-aligned corners.
///
/// # Node layout
///
/// ```text
///   node  position              planes
///   ────  ───────────────────   ─────────────────────
///     0   (1, 0, 0)             y=0  z=0
///     1   (0, 1, 0)             x=0  z=0
///     2   (1, 0, 1)             y=0  diaphragm (z=L/2=1)
///     3   (0, 1, 1)             x=0  diaphragm (z=L/2=1)
///     4   (cos45°, sin45°, 0)   z=0 only
///     5   (cos45°, sin45°, 1)   diaphragm only
/// ```
///
/// # Expected pinned DOFs (after sort+dedup, all value=0)
///
/// | Node | Planes        | DOFs pinned (offset = node×6)                  |
/// |------|---------------|------------------------------------------------|
/// |  0   | y=0, z=0      | 1(u_y) 2(u_z) 3(θ_x) 4(θ_y) 5(θ_z)           |
/// |  1   | x=0, z=0      | 6(u_x) 8(u_z) 9(θ_x) 10(θ_y) 11(θ_z)         |
/// |  2   | diaphragm,y=0 | 12(u_x) 13(u_y) 15(θ_x) 17(θ_z)               |
/// |  3   | diaphragm,x=0 | 18(u_x) 19(u_y) 22(θ_y) 23(θ_z)               |
/// |  4   | z=0           | 26(u_z) 27(θ_x) 28(θ_y)                       |
/// |  5   | diaphragm     | 30(u_x) 31(u_y) 35(θ_z)                       |
///
/// Node 2 gets u_y and θ_z from both the diaphragm group and the y=0 group, and
/// node 3 gets u_x and θ_z from both the diaphragm group and the x=0 group —
/// duplicates that `solve_shell_system` deduplicates. The unit test
/// deduplicates before asserting so the result is canonical.
///
/// Node 0 does NOT get u_x pinned (DOF 0 is free): the x=0 plane does not
/// cover node 0, which sits at x=1 (the y=0 arc endpoint).
#[test]
fn pinched_cylinder_octant_symmetry_bcs_pins_rigid_diaphragm_and_mirror_dofs() {
    // Four corner nodes of the 1/8 octant (R=1, L=2) plus two mid-arc nodes.
    // Constructed manually so this test is independent of `cylinder_octant_mesh`.
    let mid = std::f64::consts::FRAC_PI_4;
    let nodes: Vec<[f64; 3]> = vec![
        [1.0, 0.0, 0.0],             // node 0: y=0, z=0
        [0.0, 1.0, 0.0],             // node 1: x=0, z=0
        [1.0, 0.0, 1.0],             // node 2: y=0, diaphragm (z=L/2)
        [0.0, 1.0, 1.0],             // node 3: x=0, diaphragm (z=L/2)
        [mid.cos(), mid.sin(), 0.0], // node 4: z=0 only
        [mid.cos(), mid.sin(), 1.0], // node 5: diaphragm only
    ];
    let l = 2.0_f64;
    let tol = 0.01_f64; // well below min spacing (~0.77)

    let mut bcs = pinched_cylinder_octant_symmetry_bcs(&nodes, l, tol);
    // Sort + dedup: nodes on several planes appear in multiple BC groups;
    // canonical form matches what `solve_shell_system` produces before calling
    // `apply_dirichlet_row_elimination`.
    bcs.sort_by_key(|bc| bc.dof);
    bcs.dedup_by_key(|bc| bc.dof);

    // All BCs must be homogeneous.
    for bc in &bcs {
        assert_eq!(
            bc.value, 0.0,
            "BC at DOF {} must be homogeneous (value=0); got {}",
            bc.dof, bc.value
        );
    }

    let dofs: Vec<usize> = bcs.iter().map(|bc| bc.dof).collect();

    // Expected DOF indices (see table in doc-comment above).
    let expected: Vec<usize> = vec![
        1, 2, 3, 4, 5, // node 0: y=0 + z=0 (u_y, u_z, θ_x, θ_y, θ_z)
        6, 8, 9, 10, 11, // node 1: x=0 + z=0 (u_x, u_z, θ_x, θ_y, θ_z)
        12, 13, 15, 17, // node 2: diaphragm + y=0 (u_x, u_y, θ_x, θ_z)
        18, 19, 22, 23, // node 3: diaphragm + x=0 (u_x, u_y, θ_y, θ_z)
        26, 27, 28, // node 4: z=0 mirror (u_z, θ_x, θ_y)
        30, 31, 35, // node 5: diaphragm (u_x, u_y, θ_z)
    ];

    assert_eq!(
        dofs, expected,
        "pinched_cylinder_octant_symmetry_bcs pinned unexpected DOFs.\n\
         got:      {dofs:?}\n\
         expected: {expected:?}\n\
         (sorted, deduplicated, value=0 for all)"
    );
}

/// **Honest report (task 4068 step-21/22).** On the bending-dominated
/// pinched-cylinder benchmark, flat-facet MITC3+ and the degenerate substrate
/// (per-node ANALYTIC radial directors + the varying Jacobian, no ANS) each sit
/// in a measured band of the MacNeal-Harder reference on the IDENTICAL mesh /
/// BCs / loads. No ordering between the two is claimed: per-node directors
/// without ANS REINTRODUCE membrane locking (design_decisions[3];
/// formulation-review s3), so at 4×4 the metric-correct flat facet is the closer
/// of the two. The absolute ~50% / 4×4 MacNeal-Harder target is the subject of
/// decision gate #4136: neither the curved stack (0.270) nor flat MITC3+ (0.285)
/// reaches 0.5 on the 4×4 pinched cylinder.
///
/// # Why the pinched cylinder (bending-dominated)
///
/// The pinched cylinder is the bending-dominated benchmark, where flat MITC3+ and
/// the degenerate substrate are compared with no ANS in either. Directors alone
/// do NOT help there: the non-ANS degenerate substrate reads 0.1326, below flat
/// MITC3+ (0.2848) and even below bare MITC3 (0.138), because per-node directors
/// without ANS reintroduce membrane locking, so the degenerate substrate is
/// stiffer than both flat kernels. The absolute published bands live elsewhere:
/// `scordelis_lo_roof_degenerate_stack_4x4_within_bathe_lee_2014_band` for the
/// roof and `hemisphere_flat_mitc3_plus_8x8_lands_within_the_macneal_harder_band`
/// for the hemisphere.
///
/// # Observed (4×4 octant, t=3, R=300, E=3e6, ν=0.3)
///
/// | quantity              | value      | ratio to ref | band          |
/// |-----------------------|------------|--------------|---------------|
/// | flat MITC3+ radial    | 5.1962e-6  | 0.2848       | [0.24, 0.54]  |
/// | degenerate radial     | 2.4192e-6  | 0.1326       | [0.10, 0.23]  |
/// | MacNeal-Harder ref    | 1.8248e-5  | 1            |               |
#[test]
fn degenerate_and_flat_mitc3_plus_pinched_cylinder_honest_report() {
    const R: f64 = 300.0;
    const L: f64 = 600.0;
    const T: f64 = 3.0;
    const NX: usize = 4; // θ-direction divisions
    const NY: usize = 4; // z-direction divisions
    const P: f64 = 1.0;
    const MACNEAL_HARDER_REF: f64 = 1.8248e-5;

    let mat = IsotropicElastic {
        youngs_modulus: 3e6,
        poisson_ratio: 0.3,
    };

    let (nodes, connectivity) = cylinder_octant_mesh(NX, NY, R, L);
    let n_nodes = nodes.len();

    // Analytic per-node radial directors (the extraction-supplied stand-in): the
    // cylinder axis is z, so the outward surface normal at (x, y, z) is
    // (x/R, y/R, 0). This is the curvature the flat facet cannot see.
    let directors: Vec<[f64; 3]> = nodes.iter().map(|n| normalize3([n[0], n[1], 0.0])).collect();

    // Octant symmetry + rigid-diaphragm BCs (shared with the smoke test).
    let tol = 1.0_f64;
    let bcs = pinched_cylinder_octant_symmetry_bcs(&nodes, L, tol);

    // Inward radial point load F_y = −P/4 at the loaded corner (0, R, 0).
    let load_node = nodes
        .iter()
        .position(|n| n[0].abs() < tol && (n[1] - R).abs() < tol && n[2].abs() < tol)
        .expect("load node (0, R, 0) not found in mesh");
    let point_loads = vec![(load_node * 6 + 1, -P / 4.0)];

    let k_flat = build_shell_stiffnesses_mitc3_plus(&nodes, &connectivity, T, &mat);
    let k_deg = build_shell_stiffnesses_degenerate(&nodes, &connectivity, &directors, T, &mat);
    for (formulation, stiffness, band) in [
        ("flat MITC3+", k_flat, 0.24..=0.54),
        ("degenerate (no ANS)", k_deg, 0.10..=0.23),
    ] {
        let elements = assembly_elements_for(&connectivity, &stiffness);
        let u = solve_shell_system(&elements, n_nodes, &bcs, &point_loads);
        let radial = -u[load_node * 6 + 1]; // inward = positive
        let ratio = radial / MACNEAL_HARDER_REF;
        assert!(
            radial.is_finite() && radial > 0.0,
            "{formulation} radial displacement {radial:.4e} must be finite and positive \
             (inward) under the inward radial load"
        );
        assert!(
            band.contains(&ratio),
            "{formulation} radial displacement {radial:.6e} = {ratio:.4}× the \
             MacNeal-Harder reference {MACNEAL_HARDER_REF:.4e}, outside {band:?}"
        );
    }
}

/// **Observable signal (task 4069 step-13/14).** Activating the
/// assumed-natural-strain **membrane** field on the curved degenerate substrate
/// — [`shell_element_stiffness_degenerate_ans`] — moves the pinched-cylinder
/// radial displacement STRICTLY closer to the MacNeal-Harder reference than the
/// non-ANS degenerate substrate ([`shell_element_stiffness_degenerate`], task
/// 4068) on the IDENTICAL mesh / BCs / loads / directors. This is the
/// membrane-locking cure: per-node directors + a varying Jacobian REINTRODUCE
/// membrane locking (the displacement-based membrane strain carries parasitic
/// curvature-coupled energy that over-stiffens the inextensional bending mode);
/// the ANS membrane field re-interpolates the covariant membrane strain from the
/// interior tying points so that parasitic energy is filtered, softening the
/// over-stiff response toward the reference.
///
/// # Relative / directional ONLY — no absolute band is claimed
///
/// The absolute ~50% / 4×4 MacNeal-Harder accuracy band (the published
/// Bathe-Lee 2014 figure) is the subject of decision gate #4136: neither the
/// curved stack (ANS 0.165, with bubble 0.270) nor flat MITC3+ (0.285) reaches
/// 0.5 on the 4×4 pinched cylinder (see
/// `docs/architecture-audit/fea-accuracy-achievability-survey-2026-05-29.md` §6).
/// Asserting an absolute tolerance HERE would be a formulation-vs-bound false
/// premise. This test is a directional non-ANS-vs-ANS comparison on the mesh of
/// `degenerate_and_flat_mitc3_plus_pinched_cylinder_honest_report`: the non-ANS
/// degenerate substrate is ~7.5× under-predicting (ratio 0.1326; the ANS ratio is
/// 0.1652 — ample headroom for a clean directional move with no overshoot), so
/// the ANS cure can only soften toward the reference.
///
/// # Why the pinched cylinder (bending-dominated)
///
/// The ANS membrane field cures the parasitic membrane energy that per-node
/// directors add to the inextensional bending mode, and the bending-dominated
/// pinched cylinder exercises exactly that mode. The non-ANS degenerate
/// substrate is ~7.5× under there (0.1326), which leaves clear, well-signed
/// headroom for a clean directional move. The same direction shows on the
/// hemisphere (R/t=250), where the ANS field moves the degenerate ratio from
/// 0.012 to 0.371 at 4×4; this test pins it on the pinched cylinder only. The
/// Scordelis-Lo roof's absolute band is
/// `scordelis_lo_roof_degenerate_stack_4x4_within_bathe_lee_2014_band`.
#[test]
fn degenerate_shell_ans_membrane_pinched_cylinder_moves_toward_reference() {
    const R: f64 = 300.0;
    const L: f64 = 600.0;
    const T: f64 = 3.0;
    const NX: usize = 4; // θ-direction divisions
    const NY: usize = 4; // z-direction divisions
    const P: f64 = 1.0;
    const MACNEAL_HARDER_REF: f64 = 1.8248e-5;

    let mat = IsotropicElastic {
        youngs_modulus: 3e6,
        poisson_ratio: 0.3,
    };

    let (nodes, connectivity) = cylinder_octant_mesh(NX, NY, R, L);
    let n_nodes = nodes.len();

    // Analytic per-node radial directors (the extraction-supplied stand-in): the
    // cylinder axis is z, so the outward surface normal at (x, y, z) is
    // (x/R, y/R, 0). Shared verbatim with the non-ANS degenerate benchmark so the
    // ONLY difference between the two solves is the membrane B.
    let directors: Vec<[f64; 3]> = nodes.iter().map(|n| normalize3([n[0], n[1], 0.0])).collect();

    // Octant symmetry + rigid-diaphragm BCs (shared with the smoke test).
    let tol = 1.0_f64;
    let bcs = pinched_cylinder_octant_symmetry_bcs(&nodes, L, tol);

    // Inward radial point load F_y = −P/4 at the loaded corner (0, R, 0).
    let load_node = nodes
        .iter()
        .position(|n| n[0].abs() < tol && (n[1] - R).abs() < tol && n[2].abs() < tol)
        .expect("load node (0, R, 0) not found in mesh");
    let point_loads = vec![(load_node * 6 + 1, -P / 4.0)];

    // Non-ANS degenerate substrate (the baseline to beat) — task 4068.
    let k_noans = build_shell_stiffnesses_degenerate(&nodes, &connectivity, &directors, T, &mat);
    let e_noans = assembly_elements_for(&connectivity, &k_noans);
    let u_noans = solve_shell_system(&e_noans, n_nodes, &bcs, &point_loads);
    let radial_noans = -u_noans[load_node * 6 + 1]; // inward = positive

    // ANS-membrane degenerate substrate (same mesh / BCs / loads / directors).
    let k_ans = build_shell_stiffnesses_degenerate_ans(&nodes, &connectivity, &directors, T, &mat);
    let e_ans = assembly_elements_for(&connectivity, &k_ans);
    let u_ans = solve_shell_system(&e_ans, n_nodes, &bcs, &point_loads);
    let radial_ans = -u_ans[load_node * 6 + 1];

    let err_noans = (radial_noans - MACNEAL_HARDER_REF).abs();
    let err_ans = (radial_ans - MACNEAL_HARDER_REF).abs();

    // Finite & physically signed (inward, positive) under the inward radial load.
    assert!(
        radial_noans.is_finite() && radial_ans.is_finite(),
        "radial displacements must be finite: noans={radial_noans}, ans={radial_ans}"
    );
    assert!(
        radial_ans > 0.0,
        "ANS-degenerate radial displacement {radial_ans:.4e} must be positive (inward) \
         under inward radial load; a sign reversal indicates a membrane-B/BC/load bug"
    );
    // Runaway ceiling (the reference is 1.8248e-5; the ANS cure softens toward it
    // but must NOT overshoot into a runaway).
    assert!(
        radial_ans < 1.0e-3,
        "ANS-degenerate radial displacement {radial_ans:.4e} exceeds the runaway ceiling 1e-3"
    );
    // The task 4069 deliverable: the ANS membrane field is STRICTLY closer to the
    // MacNeal-Harder reference than the non-ANS degenerate substrate on the
    // identical mesh — the directional membrane-locking-cure signal.
    assert!(
        err_ans < err_noans,
        "ANS membrane field must move the radial displacement strictly toward the \
         MacNeal-Harder reference: |{radial_ans:.6e} − {MACNEAL_HARDER_REF:.6e}| = \
         {err_ans:.6e} must be < |{radial_noans:.6e} − {MACNEAL_HARDER_REF:.6e}| = \
         {err_noans:.6e}"
    );
}

/// **RED / orientation-robustness unit test (task 4128 step-1).**
///
/// A single degenerate element on a flat CCW xy-triangle with per-node
/// directors *opposing* the in-plane winding must have non-negative diagonal
/// entries in its stiffness matrix.  This test drives the sign-fix in
/// `degenerate_stiffness_core` (task 4068 bug).
///
/// # What is asserted (and what is not)
///
/// The test checks two necessary conditions:
///   (a) node-0 translational diagonals are strictly positive — a unit displacement
///       stores positive energy;
///   (b) no diagonal is negative beyond a 1e-9·kmax relative tolerance (the
///       drilling DOF θ_z about the flat normal is legitimately zero).
///
/// Diagonal non-negativity is a necessary but not sufficient condition for PSD.
/// It is sufficient here because the specific failure mode being guarded against
/// — a global sign flip of the entire K from the signed Jacobian determinant —
/// negates *all* entries uniformly, so non-negative diagonals directly catch the
/// bug.  A full eigenvalue / Cholesky PSD check is not added to keep the test
/// self-contained (no extra linear-algebra dependencies in the test crate).
///
/// # Why this configuration forces det(J) < 0
///
/// The triangle nodes [[0,0,0],[1,0,0],[0,1,0]] are wound CCW in the xy-plane,
/// so g_ξ × g_η ∝ +z.  The per-node directors are all [0,0,-1] (−z), so
/// g_ζ = (t/2)·d = (0.05)·[0,0,-1] ∝ −z.
/// det(J) = (g_ξ × g_η)·g_ζ < 0.
///
/// On the current (bug-present) code `scale = w * det < 0`, which negates the
/// entire BᵀDB contribution, flipping K to negative-definite.  The
/// translational diagonal entries k[0,0], k[1,1], k[2,2] (DOFs 0–2 of node 0)
/// become *negative* → RED.
///
/// After the fix (`det.abs()`), those diagonals are positive and no diagonal
/// is negative beyond a 1e-9 · kmax tolerance (the drilling DOF θ_z about the
/// flat normal is legitimately zero) → GREEN.
///
/// # Premises verified before writing this test
///
/// * `mat3_inverse` has a `debug_assert!(|det|>1e-12)` — the flat Jacobian
///   |det| = 0.05 >> 1e-12, so the assert passes.
/// * `lamina_frame` asserts coplanarity and non-zero area — the CCW triangle
///   satisfies both.
/// * The test is completely deterministic (no randomness, no mesh subtleties).
#[test]
fn degenerate_element_stiffness_diagonals_stay_nonnegative_when_directors_oppose_winding() {
    // Flat CCW triangle in the xy-plane.  Winding g_ξ×g_η = +z.
    let nodes: [[f64; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

    // Directors −z: opposing the +z winding → det(J) = (g_ξ×g_η)·g_ζ < 0.
    let dirs: [[f64; 3]; 3] = [[0.0, 0.0, -1.0], [0.0, 0.0, -1.0], [0.0, 0.0, -1.0]];

    let th: [f64; 3] = [0.1; 3];

    let mat = IsotropicElastic {
        youngs_modulus: 1.0e3,
        poisson_ratio: 0.3,
    };

    let k_e = shell_element_stiffness_degenerate(&nodes, &dirs, &th, &mat);

    const NDOF: usize = 18; // 3 nodes × 6 DOFs/node

    // Find the maximum diagonal value (used to set a relative tolerance on
    // the drilling DOF, which is legitimately zero on a flat element).
    let kmax = (0..NDOF)
        .map(|i| k_e.data[i * NDOF + i].abs())
        .fold(0.0_f64, f64::max);

    // (a) Node-0 translational diagonals must be strictly positive.
    //     On buggy code (signed det) the entire K is negated → they are negative.
    for dof in 0..3usize {
        let diag = k_e.data[dof * NDOF + dof];
        assert!(
            diag > 0.0,
            "node-0 translational diagonal k[{dof},{dof}] = {diag:.6e} must be \
             positive; a negative value means the signed Jacobian determinant \
             negated the entire stiffness matrix (task 4068 bug)"
        );
    }

    // (b) No diagonal may be negative beyond a 1e-9·kmax tolerance.
    //     The drilling DOF θ_z (about the flat normal) is exactly 0 on a flat
    //     element; the >= bound (not >) accommodates that exact zero.
    let tol = 1.0e-9 * kmax;
    for i in 0..NDOF {
        let diag = k_e.data[i * NDOF + i];
        assert!(
            diag >= -tol,
            "diagonal k[{i},{i}] = {diag:.6e} is negative (below −{tol:.2e}); \
             stiffness diagonals must be non-negative"
        );
    }
}

/// **Hemisphere acceptance + regression test (task 4128 step-3).**
///
/// Verifies that after the |det J| measure fix, both the non-ANS degenerate
/// substrate ([`shell_element_stiffness_degenerate`]) and the ANS-membrane
/// variant ([`shell_element_stiffness_degenerate_ans`]) produce a *positive
/// (outward)* radial displacement at the equator corner (R, 0, 0) under an
/// outward +x point load.
///
/// # What is asserted
///
/// For each variant — degenerate and degenerate+ANS — the resolved u_x at the
/// loaded corner must be:
///   (a) **finite** — no NaN / Inf (no singular stiffness matrix),
///   (b) **> 0.0** — outward, matching the load direction (the task's core
///       signal: before the fix both variants gave negative / inward displacement
///       because det(J)<0 on the hemisphere mesh flipped K),
///   (c) **< 1.0** — loose runaway ceiling matching the smoke test's `SMOKE_CEIL`
///       (~10.6× above the MacNeal-Harder reference of 0.0940; prevents a solver
///       blow-up from masquerading as a pass).
///
/// **No absolute MacNeal-Harder band is asserted here.** The reference-anchored
/// hemisphere test is `hemisphere_flat_mitc3_plus_8x8_lands_within_the_macneal_harder_band`,
/// and the stack's ratios (0.012 degenerate, 0.371 ANS at 4×4) are compared with
/// flat MITC3+ in
/// `curved_stack_is_never_meaningfully_more_accurate_than_flat_mitc3_plus_on_curved_benchmarks`.
/// This test keeps the sign-only convention of the pinched-cylinder degenerate
/// benchmarks: an absolute tolerance here would be a formulation-vs-bound false
/// premise.
///
/// # Geometry / load
///
/// MacNeal-Harder hemisphere (§3.5): quadrant mesh (4×4), R=10, T=0.04,
/// E=6.825e7, ν=0.3, with x=0/y=0 mirror-symmetry BCs and the two-point
/// quadrant load of [`hemisphere_quadrant_loads`] (+1 F_x at (R,0,0), −1 F_y at
/// (0,R,0)).  The whole model, directors included, is
/// [`hemisphere_benchmark`]`(4)`, shared with
/// [`hemisphere_with_point_loads_smoke_test_radial_displacement_is_finite_and_outward`].
///
/// Measured 4×4 radial displacement at (R,0,0): degenerate 1.1273e-3, ANS
/// 3.4843e-2.
///
/// # No-regression check
///
/// Running the complete `shell_benchmarks` suite alongside this test confirms
/// that `det.abs()` is a bitwise no-op where det>0 (cylinder octant meshes),
/// so the existing degenerate pinched-cylinder and ANS pinched-cylinder
/// benchmarks remain unchanged.
#[test]
fn degenerate_shell_hemisphere_outward_load_radial_displacement_is_outward() {
    // Loose runaway ceiling: ~10.6× above the MacNeal-Harder reference (0.0940).
    // Absolute accuracy is covered by the reference-anchored tests.
    const SMOKE_CEIL: f64 = 1.0;

    // Analytic outward radial directors: sphere centred at origin, so the
    // outward surface normal at node n is normalize(n).
    let bench = hemisphere_benchmark(4);

    // ── Non-ANS degenerate substrate ─────────────────────────────────────────
    let k_deg = build_shell_stiffnesses_degenerate(
        &bench.nodes,
        &bench.connectivity,
        &bench.directors,
        bench.thickness,
        &bench.material,
    );
    let radial_deg = bench.response(&k_deg); // u_x at (R,0,0): outward = positive

    assert!(
        radial_deg.is_finite(),
        "degenerate hemisphere: radial_disp = {radial_deg} is not finite"
    );
    assert!(
        radial_deg > 0.0,
        "degenerate hemisphere: radial_disp = {radial_deg:.4e} must be positive \
         (outward) under +F_x load; a negative value means the hemisphere mesh \
         winding still negates the stiffness (task 4068 |det| fix not applied)"
    );
    assert!(
        radial_deg < SMOKE_CEIL,
        "degenerate hemisphere: radial_disp = {radial_deg:.4e} exceeds the \
         runaway ceiling {SMOKE_CEIL}"
    );

    // ── ANS-membrane degenerate substrate ────────────────────────────────────
    let k_ans = build_shell_stiffnesses_degenerate_ans(
        &bench.nodes,
        &bench.connectivity,
        &bench.directors,
        bench.thickness,
        &bench.material,
    );
    let radial_ans = bench.response(&k_ans);

    assert!(
        radial_ans.is_finite(),
        "degenerate+ANS hemisphere: radial_disp = {radial_ans} is not finite"
    );
    assert!(
        radial_ans > 0.0,
        "degenerate+ANS hemisphere: radial_disp = {radial_ans:.4e} must be positive \
         (outward) under +F_x load; a negative value means the hemisphere mesh \
         winding still negates the stiffness (task 4068 |det| fix not applied)"
    );
    assert!(
        radial_ans < SMOKE_CEIL,
        "degenerate+ANS hemisphere: radial_disp = {radial_ans:.4e} exceeds the \
         runaway ceiling {SMOKE_CEIL}"
    );
}

/// **Observable signal (task 4065 step-3 RED / step-4 GREEN).** Activating the
/// rotation-bubble K_NB coupling on the curved degenerate+ANS-membrane substrate
/// — [`shell_element_stiffness_degenerate_ans_bubble`] — STRICTLY IMPROVES the
/// pinched-cylinder radial displacement ratio above the bubble-inert ANS baseline
/// ([`shell_element_stiffness_degenerate_ans`], task 4069).
///
/// # Observed 4×4 values (step-4 measured-gain artifact)
///
/// | Quantity               | Value         |
/// |------------------------|---------------|
/// | radial (ANS inert)     | 3.0148e-6     |
/// | ratio (ANS inert)      | 0.1652        |
/// | radial (ANS + bubble)  | 4.9289e-6     |
/// | ratio (ANS + bubble)   | 0.2701        |
/// | gain                   | +63% (+0.105) |
///
/// MacNeal-Harder reference: 1.8248e-5. Ratio 0.2701 is below the ~50%/4×4
/// target that decision gate #4136 weighs, and below flat MITC3+'s 0.2848 on the
/// identical mesh (see
/// `curved_stack_is_never_meaningfully_more_accurate_than_flat_mitc3_plus_on_curved_benchmarks`).
///
/// # Achievability (Schur/Loewner argument)
///
/// The bubble coupling K_NB ≠ 0 on curved (tilted-director) elements → the Schur
/// condensation `K* = K_NN − K_NB·K_BB⁻¹·K_BN` yields K*(bubble) ≼ K_NN (Loewner
/// order with STRICT inequality when K_NB ≠ 0, because K_BB is SPD and computed
/// consistently with K_NB from the same degenerate kinematics).  Assembly preserves
/// the order: K_assembled(bubble) ≼ K_assembled(ANS inert).  The radial displacement
/// is work-conjugate to the point load (`= fᵀK⁻¹f`), so a softer K strictly
/// increases it — hence ratio strictly rises above the ANS-inert 0.1652 toward 1.0.
///
/// # Relative / honest signal — no absolute band asserted
///
/// The absolute ~50%/4×4 MacNeal-Harder target is the subject of decision gate
/// #4136. This test asserts only the RELATIVE signal: the bubble radial
/// displacement strictly exceeds the live ANS-inert baseline, with the measured
/// ratio surfaced for FE review. The bubble improves on the ANS-inert stack but
/// not on flat MITC3+.
#[test]
fn degenerate_shell_ans_bubble_pinched_cylinder_strictly_improves_over_inert_baseline() {
    const R: f64 = 300.0;
    const L: f64 = 600.0;
    const T: f64 = 3.0;
    const NX: usize = 4; // θ-direction divisions
    const NY: usize = 4; // z-direction divisions
    const P: f64 = 1.0;
    const MACNEAL_HARDER_REF: f64 = 1.8248e-5;

    let mat = IsotropicElastic {
        youngs_modulus: 3e6,
        poisson_ratio: 0.3,
    };

    let (nodes, connectivity) = cylinder_octant_mesh(NX, NY, R, L);
    let n_nodes = nodes.len();

    // Analytic per-node radial directors (cylinder axis = z): outward normal at (x,y,z).
    // Identical to the ANS baseline so the ONLY difference between the two solves is K_NB.
    let directors: Vec<[f64; 3]> = nodes.iter().map(|n| normalize3([n[0], n[1], 0.0])).collect();

    // Octant symmetry + rigid-diaphragm BCs (shared with the ANS baseline).
    let tol = 1.0_f64;
    let bcs = pinched_cylinder_octant_symmetry_bcs(&nodes, L, tol);

    // Inward radial point load F_y = −P/4 at the loaded corner (0, R, 0).
    let load_node = nodes
        .iter()
        .position(|n| n[0].abs() < tol && (n[1] - R).abs() < tol && n[2].abs() < tol)
        .expect("load node (0, R, 0) not found in mesh");
    let point_loads = vec![(load_node * 6 + 1, -P / 4.0)];

    // ANS-inert baseline: same mesh / BCs / loads / directors, bubble K_NB disabled.
    // The ONLY difference between this and the bubble solve below is whether K_NB ≠ 0.
    // Gating against the live baseline catches a silent-inert regression (K_NB ≈ 0)
    // that a frozen constant would pass undetected.
    let k_ans =
        build_shell_stiffnesses_degenerate_ans(&nodes, &connectivity, &directors, T, &mat);
    let e_ans = assembly_elements_for(&connectivity, &k_ans);
    let u_ans = solve_shell_system(&e_ans, n_nodes, &bcs, &point_loads);
    let radial_ans = -u_ans[load_node * 6 + 1]; // inward = positive

    // ANS+bubble degenerate substrate (task 4065): same mesh / BCs / loads / directors.
    let k_bubble =
        build_shell_stiffnesses_degenerate_ans_bubble(&nodes, &connectivity, &directors, T, &mat);
    let e_bubble = assembly_elements_for(&connectivity, &k_bubble);
    let u_bubble = solve_shell_system(&e_bubble, n_nodes, &bcs, &point_loads);
    let radial_bubble = -u_bubble[load_node * 6 + 1]; // inward = positive

    let ratio = radial_bubble / MACNEAL_HARDER_REF;

    // Finite & physically signed (inward, positive) under the inward radial load.
    assert!(
        radial_bubble.is_finite(),
        "ANS+bubble pinched radial displacement must be finite: got {radial_bubble}"
    );
    assert!(
        radial_bubble > 0.0,
        "ANS+bubble pinched radial displacement {radial_bubble:.4e} must be positive (inward) \
         under inward radial load; a sign reversal indicates a B/BC/load bug"
    );
    // Runaway ceiling: bubble softens toward the reference but must not overshoot.
    assert!(
        radial_bubble < 1.0e-3,
        "ANS+bubble radial displacement {radial_bubble:.4e} exceeds the runaway ceiling 1e-3"
    );
    // STRICT improvement vs the LIVE ANS-inert baseline on the same mesh.
    // Schur/Loewner: K*(bubble) ≼ K_NN ⇒ fᵀK⁻¹f strictly increases ⇒ radial_bubble > radial_ans.
    // Using the live radial_ans guarantees that a silent-inert regression
    // (K_NB ≈ 0, radial_bubble ≈ radial_ans) fails this assertion.
    assert!(
        radial_bubble > radial_ans,
        "ANS+bubble pinched radial {radial_bubble:.4e} must STRICTLY exceed the live \
         ANS-inert baseline {radial_ans:.4e}; K_NB=0 (silent-inert regression) would \
         yield radial_bubble ≈ radial_ans and fail this gate. \
         ratio={ratio:.6}; bubble gain={:.4e}",
        radial_bubble - radial_ans,
    );
    // Surface the measured ratio for FE review (no band-gaming; the absolute target is
    // decision gate #4136's).
    // OBSERVED 4×4: radial=4.9289e-6, ratio=0.2701 — see docstring for full measured-gain table.
}

/// **Honest-report benchmark (task 4065 step-5/6).** Activating the rotation-bubble
/// K_NB coupling on the curved degenerate+ANS-membrane hemisphere
/// — [`shell_element_stiffness_degenerate_ans_bubble`] — records the post-activation
/// radial displacement ratio for FE review (design doc §6).
///
/// # Why hemisphere is an honest-report (not a strict-improvement gate)
///
/// The hemisphere (R/t = 250, double curvature, 32 triangles at 4×4) is the
/// highest-risk benchmark for the bubble coupling: membrane domination and high
/// R/t mean even small formulation noise can obscure the bending improvement.
/// Per Leo decision A (esc-4065-247) and the 3513/3819/4136:C honest-bound
/// precedent, this test asserts only:
/// 1. The result is finite and outward-signed (correct mechanics, 4128-sign-fixed).
/// 2. NON-REGRESSION: the bubble radial displacement is not below the live
///    ANS-inert baseline — the bubble does not make the hemisphere WORSE (by the
///    Schur/Loewner softening argument).
/// 3. The measured ratio is surfaced in the assert message for FE review.
///    Decision gate #4136 weighs absolute accuracy; on this mesh the stack reads
///    0.388 against flat MITC3+'s 0.676 (see
///    `curved_stack_is_never_meaningfully_more_accurate_than_flat_mitc3_plus_on_curved_benchmarks`).
///
/// # Achievability
///
/// Curved hemisphere elements have non-parallel directors ⇒ K_NB ≠ 0 (proven at
/// element level in step-1). Static condensation gives K*(bubble) ≼ K_NN (Loewner),
/// so the work-conjugate outward displacement does not decrease. The non-regression
/// gate against the live ANS-inert baseline is therefore achievable by the same
/// Schur/Loewner argument.
///
/// # Observed 4×4 values (step-6 measured-gain artifact)
///
/// | Quantity                | Value          |
/// |-------------------------|----------------|
/// | radial (ANS inert)      | 3.4843e-2      |
/// | ratio (ANS inert)       | 0.3707         |
/// | radial (ANS + bubble)   | 3.6512e-2      |
/// | ratio (ANS + bubble)    | 0.3884         |
/// | gain                    | +4.8% (+0.018) |
///
/// MacNeal-Harder reference: 0.0940; modest gain expected at R/t=250 4×4.
/// The absolute ~50%/4×4 target is the subject of decision gate #4136.
#[test]
fn degenerate_shell_ans_bubble_hemisphere_honest_report() {
    const SMOKE_CEIL: f64 = 1.0; // runaway ceiling: ~10.6× above reference

    // Same model as the 4068/4069 hemisphere tests: analytic outward radial
    // directors, x=0 / y=0 mirror-symmetry BCs, P/2 at both load points; the
    // response is u_x at (R, 0, 0).
    let bench = hemisphere_benchmark(4);

    // ANS-inert baseline on the same mesh: bubble K_NB disabled.
    // Gating the non-regression check against the live baseline (not a frozen constant)
    // catches a future case where the inert substrate improves but the bubble coupling
    // degrades — a frozen constant would pass silently; the live baseline would not.
    let k_ans = build_shell_stiffnesses_degenerate_ans(
        &bench.nodes,
        &bench.connectivity,
        &bench.directors,
        bench.thickness,
        &bench.material,
    );
    let radial_ans = bench.response(&k_ans); // u_x at (R,0,0): outward = positive

    // ANS+bubble degenerate substrate (task 4065).
    let k_bubble = build_shell_stiffnesses_degenerate_ans_bubble(
        &bench.nodes,
        &bench.connectivity,
        &bench.directors,
        bench.thickness,
        &bench.material,
    );
    let radial_bubble = bench.response(&k_bubble); // u_x at (R,0,0): outward = positive

    let ratio = radial_bubble.abs() / bench.reference;

    // Finite and physically signed (outward, positive) under the outward radial load.
    assert!(
        radial_bubble.is_finite(),
        "ANS+bubble hemisphere: radial_disp = {radial_bubble} is not finite"
    );
    assert!(
        radial_bubble > 0.0,
        "ANS+bubble hemisphere: radial_disp = {radial_bubble:.4e} must be positive \
         (outward) under +F_x load; sign reversal indicates a B/BC/load bug"
    );
    // Runaway ceiling: ~10.6× above the MacNeal-Harder reference.
    assert!(
        radial_bubble < SMOKE_CEIL,
        "ANS+bubble hemisphere: radial_disp = {radial_bubble:.4e} exceeds the \
         runaway ceiling {SMOKE_CEIL}"
    );
    // NON-REGRESSION vs the LIVE ANS-inert baseline on the same mesh.
    // Schur/Loewner softening guarantees K*(bubble) ≼ K(ANS inert) ⇒ displacement
    // cannot decrease.  The 1e-9 relative tolerance absorbs floating-point
    // reproducibility noise without masking a real regression.
    // Using the live radial_ans ensures this gate tracks the inert substrate — if
    // the inert baseline later improves and the bubble coupling degrades below it,
    // this assertion catches the regression.
    let regression_floor = radial_ans * (1.0 - 1e-9);
    assert!(
        radial_bubble >= regression_floor,
        "ANS+bubble hemisphere non-regression violated: radial_bubble={radial_bubble:.4e} < \
         live ANS-inert baseline {radial_ans:.4e} (floor {regression_floor:.4e}). \
         Schur/Loewner guarantees softening; a violation means K_NB has a sign error or \
         the bubble condensation is increasing stiffness. \
         ratio={ratio:.6}.",
    );
    // Surface the measured ratio for FE review (design doc §6 honest-report; the
    // absolute target is decision gate #4136's). No band-gaming: only the
    // non-regression gate is asserted.
    // OBSERVED 4×4: radial=3.6512e-2, ratio=0.3884 — see docstring for full table.
}
