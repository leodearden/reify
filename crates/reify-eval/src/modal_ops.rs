//! Compute trampoline for `modal::free_vibration` — the `fn modal_analysis`
//! `@optimized` target (task ζ, docs/prds/v0_3/modal-analysis.md §10).
//!
//! Hosts the modal free-vibration FEA solve (assemble K + M, free-DOF
//! eigensolve via `reify-solver-elastic`) and the `Value`-shaping trampoline.
//! Lives in `reify-eval` — not `reify-stdlib` — because the solve needs
//! `reify-solver-elastic` (which `reify-stdlib` does not depend on); `reify-eval`
//! depends on both. Mirrors `compute_targets/buckling.rs`.
//!
//! `solve_modal_core` is the core FEA eigensolve; the public
//! `solve_modal_analysis_trampoline` wires it into the `@optimized` dispatch
//! path (registered as `modal::free_vibration` in `compute_targets::mod`). The
//! trampoline transitively reaches the mesh / projection / density-guard helpers,
//! so they need no `#[allow(dead_code)]`. `ModalCoreResult` keeps a struct-level
//! `#[allow(dead_code)]`: several fields (eigenvalues, `phi_free`, the `m_free`
//! handle, the convergence counts) are read only by the unit tests; `phi_full`
//! is read by both the trampoline (serialized as `Mode.shape`) and the tests.

use std::collections::BTreeSet;
use std::f64::consts::PI;

use faer::sparse::{SparseRowMat, Triplet};

use reify_core::{Diagnostic, DiagnosticCode, DimensionVector};
use reify_ir::{OpaqueState, PersistentMap, StructureInstanceData, StructureTypeId, Value};
use reify_solver_elastic::{
    AssemblyElement, AssemblyMode, DirichletBc, EigenSolverOptions, EigenSolverResult,
    ElementOrder, ElementStiffness, IsotropicElastic, JointStiffness, add_joint_stiffness,
    assemble_global_stiffness, consistent_element_mass_tet_p1, consistent_element_mass_tet_p2,
    ShiftInvertFailure, element_stiffness, solve_eigen_dense, try_solve_eigen_shift_invert,
};
// Not re-exported from the crate root: the shift-contract C5 rule belongs beside
// the other shift helpers, and this is the module path to it.
use reify_solver_elastic::eigensolve::conservative_shift_provenance;
use reify_stdlib::dynamics::mass_props::{MassProperties, resolve_density_strict};
use reify_stdlib::modal::free_vibration::{
    eigenvalue_to_frequency_hz, frequency_hz_to_eigenvalue, is_rigid_body_mode,
    mass_normalization_scale, modal_participation_mass, rayleigh_damping_ratio,
    total_damping_ratio,
};
use reify_stdlib::modal::trampoline::{ModalCacheKey, TransientCacheKey};
use reify_stdlib::modal::transient::{
    PreparedIntegrator, dominant_antinode_among, dominant_antinode_index, harmonic_force_at,
    impulse_force_at, integrate_prepared, prepare_modal_integrator, reconstruct_series,
    sampled_force_at, solve_modal_response, step_force_at, uniform_time_grid,
};
use reify_stdlib::resolve_body_mass;

use crate::arg_acceptance::{
    angle_spec, dimensionless_spec, force_spec, frequency_spec, impulse_spec, length_spec,
    time_spec,
};
use crate::compute_targets::result_topology::carried_topology_from_result;
use crate::compute_targets::stdlib_inputs::{
    DecodeFailure, DecodeStdlibInput, InputDecodeError, Target, decode_target, positional,
    read_list, read_positional, read_vec3, required_field, required_field_or_bare,
    required_value, structure_fields,
};
use crate::topology_selectors::{nodes_for_faces, resolve_against_carried_topology};
use crate::{CancellationHandle, ComputeOutcome, RealizationReadHandle};

// ---------------------------------------------------------------------------
// Beam mesh
// ---------------------------------------------------------------------------

/// P1-tet beam mesh shared by [`solve_modal_core`] and its unit tests.
///
/// Layout: X = beam axis (length), Y = width, Z = height (bending axis) —
/// identical to `compute_targets::elastic_static::solve_cantilever_fea`.
pub(crate) struct BeamMesh {
    /// Node coordinates `[x, y, z]`, length `n_nodes`.
    pub(crate) nodes: Vec<[f64; 3]>,
    /// Element connectivity; each tet is `[n0, n1, n2, n3]` (positive Jacobian).
    pub(crate) tets: Vec<[usize; 4]>,
}

/// Build a Freudenthal hex-split P1-tet beam mesh with shear-locking-aware `nx`
/// scaling.
///
/// `nz = 6` fixed; `nx ∝ nz·(L/h)` (rounded, clamped ≥ 1) keeps the bending-plane
/// (XZ) elements near-cubic so the P1 constant-strain tets do not lock in
/// bending; `ny = 1` (bending is about Y). This mirrors `solve_cantilever_fea`'s
/// meshing so the modal mesh matches the validated elastic-static pattern.
// G-allow: modal::free_vibration ComputeFn pipeline (task #4066, done) — beam-mesh builder reached only via the fn-pointer registered in compute_targets::register_compute_fns (mod.rs:140), which the orphan audit cannot trace. Wired + tested in this file.
pub(crate) fn build_beam_mesh(length: f64, width: f64, height: f64) -> BeamMesh {
    let nz: usize = 6;
    // Clamp to ≥ 1 to handle degenerate geometry (height ≈ or ≫ length).
    let nx: usize = ((length / height * nz as f64).round() as usize).max(1);
    let ny: usize = 1;
    let nx1 = nx + 1;
    let ny1 = ny + 1;
    let nz1 = nz + 1;
    let n_nodes = nx1 * ny1 * nz1;

    let node_idx = |ix: usize, iy: usize, iz: usize| -> usize { iz * ny1 * nx1 + iy * nx1 + ix };
    let node_coord = |ix: usize, iy: usize, iz: usize| -> [f64; 3] {
        [
            ix as f64 * length / nx as f64,
            iy as f64 * width / ny as f64,
            iz as f64 * height / nz as f64,
        ]
    };

    let mut nodes = vec![[0.0_f64; 3]; n_nodes];
    for iz in 0..nz1 {
        for iy in 0..ny1 {
            for ix in 0..nx1 {
                nodes[node_idx(ix, iy, iz)] = node_coord(ix, iy, iz);
            }
        }
    }

    // Freudenthal 6-tet decomposition of each hex sharing the body diagonal
    // c[0]→c[6]; node order chosen for a positive Jacobian (cf. elastic_static).
    let mut tets: Vec<[usize; 4]> = Vec::with_capacity(nx * ny * nz * 6);
    for hz in 0..nz {
        for hy in 0..ny {
            for hx in 0..nx {
                let c = [
                    node_idx(hx, hy, hz),
                    node_idx(hx + 1, hy, hz),
                    node_idx(hx + 1, hy + 1, hz),
                    node_idx(hx, hy + 1, hz),
                    node_idx(hx, hy, hz + 1),
                    node_idx(hx + 1, hy, hz + 1),
                    node_idx(hx + 1, hy + 1, hz + 1),
                    node_idx(hx, hy + 1, hz + 1),
                ];
                tets.extend_from_slice(&[
                    [c[0], c[1], c[2], c[6]],
                    [c[0], c[2], c[3], c[6]],
                    [c[0], c[5], c[1], c[6]],
                    [c[0], c[3], c[7], c[6]],
                    [c[0], c[4], c[5], c[6]],
                    [c[0], c[7], c[4], c[6]],
                ]);
            }
        }
    }

    BeamMesh { nodes, tets }
}

/// The finite-element discretization [`solve_modal_core`] assembles `K`/`M` over,
/// with the element order carried by the variant.
///
/// `P1` borrows the original 4-node [`BeamMesh`] and assembles the constant-strain
/// path directly. `P2` carries a *pre-promoted* 10-node tet mesh (edge-midpoint
/// nodes already inserted). Promoting once in the caller and handing the result
/// here lets the Dirichlet BC realization and the K/M assembly share a single
/// `promote_beam_mesh_to_p2` walk instead of each recomputing it — eliminating the
/// duplicated O(elements) promotion and the latent risk of the two promotion sites
/// drifting (the trampoline previously promoted once for BCs and `solve_modal_core`
/// promoted again for assembly).
pub(crate) enum ModalMesh<'a> {
    /// P1 constant-strain path: the 4-node beam mesh, used directly.
    P1(&'a BeamMesh),
    /// P2 path: the pre-promoted 10-node tet mesh (`nodes`, `tets`).
    P2 {
        nodes: &'a [[f64; 3]],
        tets: &'a [[usize; 10]],
    },
}

impl ModalMesh<'_> {
    /// The node coordinates this discretization assembles against — the P1 mesh
    /// nodes, or the promoted P2 node set. The BC realization selects constrained
    /// DOFs by node coordinate over exactly this set, so the BC DOF indices line up
    /// with the assembled `K`/`M` node numbering.
    fn nodes(&self) -> &[[f64; 3]] {
        match self {
            ModalMesh::P1(mesh) => &mesh.nodes,
            ModalMesh::P2 { nodes, .. } => nodes,
        }
    }
}

// ---------------------------------------------------------------------------
// Core modal solve
// ---------------------------------------------------------------------------

/// Output of [`solve_modal_core`].
///
/// Field consumption is staged: `frequencies` / `phi_full` / `n_nodes` are
/// pinned now (step 3/4); `eigenvalues` / `phi_free` / `m_free` feed mass
/// normalization + participation mass (steps 5–8); `participation_mass` is the
/// per-mode effective mass along the reference direction (step 8);
/// `converged` / `n_converged` feed the convergence diagnostics (steps 9–10) and
/// the trampoline outcome (step 14). `#[allow(dead_code)]` covers the
/// not-yet-read fields during that staged build-up.
#[allow(dead_code)]
pub(crate) struct ModalCoreResult {
    /// Natural frequencies (Hz), ascending. One per returned mode.
    pub(crate) frequencies: Vec<f64>,
    /// Eigenvalues `λ = ω²` (rad²/s²), ascending by |λ|. One per mode.
    pub(crate) eigenvalues: Vec<f64>,
    /// Free-DOF mode shapes (length `n_free`), one per mode.
    pub(crate) phi_free: Vec<Vec<f64>>,
    /// Full-DOF mode shapes (length `3·n_nodes`, `0.0` at constrained DOFs).
    /// Read by the trampoline to serialize `Mode.shape` as per-node Vector3.
    pub(crate) phi_full: Vec<Vec<f64>>,
    /// Effective modal participation mass `m_eff,i = (φ_iᵀ·M_free·d_free)²`
    /// along the reference direction (φ mass-normalized), one per mode. Summed
    /// over a complete basis it equals the total translational mass along the
    /// reference direction (the completeness identity, PRD §4.1/§4.3).
    pub(crate) participation_mass: Vec<f64>,
    /// Free×free mass matrix `M_free` (feeds mass normalization + participation).
    pub(crate) m_free: SparseRowMat<usize, f64>,
    /// Mesh node count.
    pub(crate) n_nodes: usize,
    /// `true` iff the eigensolver returned all requested modes.
    pub(crate) converged: bool,
    /// Number of eigenpairs the underlying solver reported converged.
    pub(crate) n_converged: usize,
    /// Frobenius norm `‖M‖_F` of the full assembled consistent mass matrix —
    /// a BC-independent conditioning / sanity diagnostic surfaced on
    /// `ModalResult.mass_matrix_norm` (PRD §4.1).
    pub(crate) mass_matrix_norm: f64,
    /// Frobenius norm `‖K‖_F` of the full assembled stiffness matrix —
    /// the companion `ModalResult.stiffness_matrix_norm` diagnostic (PRD §4.1).
    pub(crate) stiffness_matrix_norm: f64,
    /// Non-fatal diagnostics surfaced by the solve: `W_ModalRigidBodyMode` (a
    /// near-zero / rigid-body mode → possible under-constraint) and
    /// `W_ModalConvergence` (fewer modes converged than requested). Message-
    /// based (`code: None`) per design_decision #6; the trampoline forwards
    /// these into the `ComputeOutcome` (step 14).
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// The assembled, BC- and `n_modes`-independent product of the modal solve: the
/// global stiffness `K` and consistent mass `M` (at the discretization's element
/// order), plus the `‖K‖_F`/`‖M‖_F` Frobenius norms and the node count.
///
/// This is exactly the expensive part the task-κ warm-state cache holds: it
/// depends only on the geometry + material + element order (the `ModalCacheKey`
/// inputs, in reify-stdlib), NOT on the boundary conditions, `n_modes`, or any
/// eigen knob — so one `ModalAssembly` is reused by [`eigensolve_modal`] across
/// calls that differ only in those. Deliberately omits node coordinates: a cache
/// HIT rebuilds the cheap mesh solely to realize the Dirichlet BCs by coordinate
/// (geometry + element order are in the key, so the rebuilt node count always
/// matches the cached assembly).
///
/// Holds faer `SparseRowMat<usize, f64>` directly — Vec-backed, hence
/// `Send + Sync + Clone + 'static`, so the cache wrapper stores it in an
/// `OpaqueState` with no CSR-component round-trip. `Clone` is the faer matrix
/// clone, used when recovering the cached assembly for reuse.
#[derive(Clone)]
pub(crate) struct ModalAssembly {
    /// Global stiffness matrix `K` over the full DOF set.
    pub(crate) k_full: SparseRowMat<usize, f64>,
    /// Global consistent mass matrix `M` over the full DOF set.
    pub(crate) m_full: SparseRowMat<usize, f64>,
    /// Frobenius norm `‖M‖_F` of the full consistent mass matrix (BC-independent
    /// conditioning diagnostic; copied onto `ModalResult.mass_matrix_norm`).
    pub(crate) mass_matrix_norm: f64,
    /// Frobenius norm `‖K‖_F` of the full stiffness matrix
    /// (`ModalResult.stiffness_matrix_norm`).
    pub(crate) stiffness_matrix_norm: f64,
    /// Mesh node count (P1 4-node, or P2 promoted 10-node); `K`/`M` order = 3·it.
    pub(crate) n_nodes: usize,
}

/// Assemble the global stiffness `K` and consistent mass `M` over a prebuilt
/// [`ModalMesh`] at its element order, returning a [`ModalAssembly`] (the
/// matrices plus their `‖K‖_F`/`‖M‖_F` norms and the node count).
///
/// The expensive, BC-/`n_modes`-independent half of [`solve_modal_core`] — the
/// product the task-κ warm-state cache holds so it can be amortized across calls
/// that change only the eigensolve inputs. The assembly logic is MOVED verbatim
/// from the original `solve_modal_core`, so its output is bit-identical.
///
/// P1 keeps the original constant-strain path bit-for-bit. P2 receives a
/// pre-promoted 10-node mesh (edge-midpoint nodes already inserted by the
/// caller) and assembles the quadratic stiffness + the exact
/// (degree-4-integrated) consistent mass over it — the lever that resolves
/// bending curvature and removes the P1 lock (task 4066). Both orders route
/// through the shared generic `assemble_global_matrix` (K and M differ only in
/// the per-element kernel). Everything downstream (free-DOF projection,
/// participation metric, eigensolve, scatter-back) is DOF-index based and
/// element-order agnostic, so it consumes the resulting `(n_nodes, k_full,
/// m_full)` unchanged regardless of order.
// G-allow: modal::free_vibration ComputeFn pipeline (task #4066, done) — K/M assembler reached only via the fn-pointer registered in compute_targets::register_compute_fns (mod.rs:140), which the orphan audit cannot trace. Wired + tested in this file.
pub(crate) fn assemble_modal_km(
    mesh: ModalMesh<'_>,
    density: f64,
    material: &IsotropicElastic,
) -> ModalAssembly {
    let (n_nodes, k_full, m_full) = match mesh {
        ModalMesh::P1(mesh) => {
            let k_full = assemble_global_matrix(&mesh.nodes, &mesh.tets, |phys| {
                element_stiffness(ElementOrder::P1, &phys[..], material)
            });
            let m_full = assemble_global_matrix(&mesh.nodes, &mesh.tets, |phys| {
                consistent_element_mass_tet_p1(phys, density)
            });
            (mesh.nodes.len(), k_full, m_full)
        }
        ModalMesh::P2 { nodes, tets } => {
            let k_full = assemble_global_matrix(nodes, tets, |phys| {
                element_stiffness(ElementOrder::P2, &phys[..], material)
            });
            let m_full = assemble_global_matrix(nodes, tets, |phys| {
                consistent_element_mass_tet_p2(phys, density)
            });
            (nodes.len(), k_full, m_full)
        }
    };

    // ---- Matrix-norm diagnostics (‖K‖_F, ‖M‖_F over the full assembly) -----
    // Computed before any free-DOF projection consumes the matrices: these are
    // BC-independent conditioning diagnostics of the discretization itself
    // (surfaced on ModalResult.{stiffness,mass}_matrix_norm).
    let stiffness_matrix_norm = frobenius_norm(&k_full);
    let mass_matrix_norm = frobenius_norm(&m_full);

    ModalAssembly {
        k_full,
        m_full,
        mass_matrix_norm,
        stiffness_matrix_norm,
        n_nodes,
    }
}

/// The `W_ModalConvergence` warning for a solve that returned `n_returned` of
/// `n_requested` modes, `residual_check_failures` of which failed the
/// eigensolver's post-solve residual check — or `None` when every requested
/// mode came back verified.
///
/// ONE template with two optional clauses (a count shortfall, unverified
/// pairs), so the two facts cannot drift into two templates.  Uncoded, like
/// every convergence warning before it.
fn modal_convergence_warning(
    n_returned: usize,
    n_requested: usize,
    residual_check_failures: usize,
) -> Option<Diagnostic> {
    let shortfall = (n_returned < n_requested).then(|| {
        format!(
            "eigensolver returned {n_returned} of {n_requested} requested modes; \
             the result is partial (raise max_iters/tol or lower n_modes)."
        )
    });
    let unverified = (residual_check_failures > 0).then(|| {
        format!(
            "{residual_check_failures} of the {n_returned} returned modes failed the \
             eigensolver's post-solve residual check and are not verified eigenpairs."
        )
    });
    let clauses: Vec<String> = shortfall.into_iter().chain(unverified).collect();
    (!clauses.is_empty())
        .then(|| Diagnostic::warning(format!("W_ModalConvergence: {}", clauses.join(" "))))
}

/// Eigensolve over a prebuilt [`ModalAssembly`]: project `K`/`M` to the free-DOF
/// subspace, solve `K_free φ = λ M_free φ`, and scatter the mode shapes back to
/// the full DOF space.
///
/// The cheap, BC-/`n_modes`-dependent half of [`solve_modal_core`]: it consumes
/// an assembly that [`assemble_modal_km`] (or the task-κ cache) produced, so the
/// expensive assembly is never redone for a call that only changes the BCs or an
/// eigen knob. `n_nodes` and the `‖K‖_F`/`‖M‖_F` norms are read straight off the
/// assembly and forwarded onto the returned [`ModalCoreResult`].
///
/// Operates in the free-DOF subspace (extracting `K_free` / `M_free` over the
/// non-Dirichlet DOFs) rather than via row elimination, which would inject
/// spurious unit-diagonal eigenpairs (design_decision #3, mirroring
/// `buckling_kernel`). Homogeneous Dirichlet BCs only; `DirichletBc.value` is
/// ignored.
///
/// `reference_direction` is the (unit) direction along which the per-mode
/// effective participation mass `m_eff,i = (φ_iᵀ·M_free·d_free)²` is computed;
/// it is broadcast to every free node's three translational DOFs to form
/// `d_free` (the caller is responsible for supplying a unit vector — see the
/// trampoline). It does not affect the eigensolve, only the participation field.
// G-allow: modal::free_vibration ComputeFn pipeline (task #4066, done) — generalized eigensolve reached only via the fn-pointer registered in compute_targets::register_compute_fns (mod.rs:140), which the orphan audit cannot trace. Wired + tested in this file.
pub(crate) fn eigensolve_modal(
    assembly: &ModalAssembly,
    reference_direction: [f64; 3],
    bcs: &[DirichletBc],
    eigen_opts: &EigenSolverOptions,
) -> ModalCoreResult {
    let n_nodes = assembly.n_nodes;
    let n_dofs = 3 * n_nodes;
    // Forward the assembly's BC-independent norms onto the result unchanged.
    let stiffness_matrix_norm = assembly.stiffness_matrix_norm;
    let mass_matrix_norm = assembly.mass_matrix_norm;

    // ---- Free-DOF subspace map (Dirichlet-only; no MPC) -------------------
    let mut is_constrained = vec![false; n_dofs];
    for bc in bcs {
        if bc.dof < n_dofs {
            is_constrained[bc.dof] = true;
        }
    }
    let mut free_of_full = vec![usize::MAX; n_dofs]; // full DOF → free index
    let mut full_of_free: Vec<usize> = Vec::new(); // free index → full DOF
    for (g, &constrained) in is_constrained.iter().enumerate() {
        if !constrained {
            free_of_full[g] = full_of_free.len();
            full_of_free.push(g);
        }
    }
    let n_free = full_of_free.len();

    // ---- Extract free×free submatrices ------------------------------------
    let k_free = project_free(&assembly.k_full, &free_of_full, n_free);
    let m_free = project_free(&assembly.m_full, &free_of_full, n_free);

    // ---- Participation metric  md = M_free · d_free -----------------------
    // d_free broadcasts the reference direction to every free node's three
    // translational DOFs (axis = full DOF index mod 3). Precomputing
    // md = M_free·d_free once lets the per-mode participation factor be a single
    // dot product p_i = φ_iᵀ·M_free·d_free = φ_i·md (M_free symmetric).
    let d_free: Vec<f64> = full_of_free
        .iter()
        .map(|&g| reference_direction[g % 3])
        .collect();
    let md = m_matvec(&m_free, &d_free);

    // ---- Generalized eigensolve  K_free φ = λ M_free φ --------------------
    // A connected 3-D elastic solid has a 6-dimensional rigid-body null space, so
    // K_free is SPD (hence Cholesky-factorable) only once the Dirichlet BCs remove
    // all six rigid-body modes — which needs at least 6 constrained DOFs. Fewer
    // than that leaves K_free singular, and the shift-invert path factors K up
    // front, so it would PANIC on such an under-constrained model.
    //
    // This count is a NECESSARY condition for SPD-ness, never a sufficient one:
    // a Pinned-only support set constrains one Z DOF per face node (≥ 6, so this
    // detector stays quiet) yet still leaves 3–4 rigid-body modes alive. It is
    // therefore kept only as a CHEAP FAST PATH for the common no/insufficient-
    // supports user error — skipping a factorization that is known in advance to
    // fail — and is NOT load-bearing for panic-safety. That guarantee lives in
    // `solve_generalized_eigen`, which measures SPD-ness directly via
    // `try_solve_eigen_shift_invert` (task 6663).
    const RIGID_BODY_DOFS: usize = 6;
    let under_constrained = n_dofs.saturating_sub(n_free) < RIGID_BODY_DOFS;
    let GeneralizedEigenOutcome { result: eig, fault } =
        solve_generalized_eigen(&k_free, &m_free, eigen_opts.clone(), under_constrained);

    // ---- Convert λ→f and scatter φ_free → φ_full --------------------------
    let n_modes_out = eig.eigenvalues.len();
    let mut frequencies = Vec::with_capacity(n_modes_out);
    let mut eigenvalues = Vec::with_capacity(n_modes_out);
    let mut phi_free = Vec::with_capacity(n_modes_out);
    let mut phi_full = Vec::with_capacity(n_modes_out);
    let mut participation_mass = Vec::with_capacity(n_modes_out);
    for i in 0..n_modes_out {
        let lambda = eig.eigenvalues[i];
        eigenvalues.push(lambda);
        frequencies.push(eigenvalue_to_frequency_hz(lambda));

        // Mass-normalize so that φᵀ·M_free·φ = 1 (PRD §7.5): scale the raw
        // eigenvector by 1/√(generalized mass). A degenerate (≤ 0) generalized
        // mass yields a 0.0 scale (the helper's guard) — the mode collapses to
        // zero rather than producing NaN/∞.
        let mut phi_f: Vec<f64> = eig.eigenvectors.col_as_slice(i).to_vec();
        let m_phi = m_matvec(&m_free, &phi_f);
        let generalized_mass: f64 = phi_f.iter().zip(m_phi.iter()).map(|(a, b)| a * b).sum();
        let scale = mass_normalization_scale(generalized_mass);
        for x in &mut phi_f {
            *x *= scale;
        }

        // Effective participation mass along the reference direction (φ now
        // mass-normalized): factor p_i = φ_iᵀ·M_free·d_free = φ_i·md, then
        // m_eff,i = p_i² (PRD §4.1/§4.3). Summed over a complete basis this
        // equals the total translational mass along d (completeness identity).
        let p_i: f64 = phi_f.iter().zip(md.iter()).map(|(a, b)| a * b).sum();
        participation_mass.push(modal_participation_mass(p_i));

        let mut phi_u = vec![0.0_f64; n_dofs];
        for (free_i, &g) in full_of_free.iter().enumerate() {
            phi_u[g] = phi_f[free_i];
        }
        phi_free.push(phi_f);
        phi_full.push(phi_u);
    }

    // ---- Diagnostics (message-based, code: None; design_decision #6) ------
    let mut diagnostics: Vec<Diagnostic> = Vec::new();

    // ---- Enforce the ascending-frequency contract explicitly --------------
    // stdlib `first_frequency`/`mode_frequency` and the ModalResult contract
    // require modes[0] to be the fundamental. The eigensolver returns eigenpairs
    // ascending by |λ|, which equals ascending-frequency ONLY because λ = ω² ≥ 0
    // for free vibration (K PSD, M PD); a spurious negative-λ eigenpair (clamped
    // to f = 0 by eigenvalue_to_frequency_hz) could otherwise land out of |λ|
    // order and displace the fundamental. A stable sort by frequency is a no-op
    // in the normal case but makes the ordering self-enforcing rather than
    // dependent on the solver invariant (suggestion 3 / architecture).
    if let Some(order) = frequency_ascending_order(&frequencies) {
        if order.iter().enumerate().any(|(i, &src)| i != src) {
            frequencies = permute_by(frequencies, &order);
            eigenvalues = permute_by(eigenvalues, &order);
            participation_mass = permute_by(participation_mass, &order);
            phi_free = permute_by(phi_free, &order);
            phi_full = permute_by(phi_full, &order);
        }
        debug_assert!(
            frequencies.windows(2).all(|w| w[0] <= w[1]),
            "modal frequencies must be sorted ascending after the reorder",
        );
    } else {
        // Fail-closed: surface the pathology structurally, not only via the
        // transient WARN log inside frequency_ascending_order — a NaN ω does
        // not trip the rigid-body check below (NaN comparisons are always
        // `false`), so without this a caller inspecting `diagnostics` would
        // see no evidence of the non-finite frequency (suggestion 1 /
        // robustness).
        diagnostics.push(non_finite_frequency_diagnostic(frequencies.len()));
    }

    // Rigid-body / spurious near-zero modes: ω ≈ 0 signals an under-constrained
    // model. RIGID_BODY_OMEGA_TOL sits in the wide gap between rigid modes
    // (ω → 0) and the lowest flexible angular frequency of any realistic stiff
    // metal part (≫ 1 rad/s ≈ 0.16 Hz) — see step-9's measured spectrum.
    const RIGID_BODY_OMEGA_TOL: f64 = 1.0; // rad/s
    for (i, &f) in frequencies.iter().enumerate() {
        let omega = 2.0 * PI * f;
        if is_rigid_body_mode(omega, RIGID_BODY_OMEGA_TOL) {
            // σ from `eig.shift` — the shift ACTUALLY used — for the same
            // reason `W_ShiftSkippedModes` below names it from there: both
            // clauses tell the author to move a σ, so neither may name a σ the
            // solve might not have applied.
            diagnostics.push(rigid_body_mode_diagnostic(
                i,
                omega,
                RIGID_BODY_OMEGA_TOL,
                eig.shift,
            ));
        }
    }

    // Why the solve returned nothing, when it returned nothing. Matched rather
    // than tested carrier by carrier: each fault names a DIFFERENT remedy, so an
    // implementation able to report two at once can send an author to fix the
    // wrong thing. [`ModalSolveFault`] carries the rationale.
    //
    // δ (#7261) landed the rest of the shift's surfacing beside this match: the
    // λ-space read in `extract_eigen_knobs` and the `W_ShiftSkippedModes`
    // provenance warning below. The refusal stays HERE, in the fault match,
    // because it is a fault; the warning is deliberately not a fourth arm.
    match fault {
        ModalSolveFault::None => {}
        // The `W_ModalRigidBodyMode` prefix is deliberate: the model IS
        // under-constrained, and existing assertions and consumer grouping keys
        // key on it. The companion `Error` is what makes the outcome impossible
        // to walk past — unlike every other rigid-body warning this one has NO
        // frequencies behind it, and stdlib `first_frequency` reads an
        // out-of-bounds `result.modes[0]` as a silent `Undef`, so a warning
        // alone would pass every `errors.is_empty()` gate in the pipeline.
        ModalSolveFault::SingularKOverCeiling => {
            diagnostics.push(Diagnostic::warning(format!(
                "W_ModalRigidBodyMode: K_free is singular (the model is \
                 under-constrained) and n_free = {n_free} exceeds the \
                 dense-fallback ceiling {DENSE_FALLBACK_MAX_DIM}; no modes were \
                 computed. Add supports that remove all six rigid-body modes."
            )));
            diagnostics.push(Diagnostic::error(format!(
                "E_ModalNoModesComputed: the modal solve returned NO modes \
                 (n_free = {n_free}, K_free singular above the dense-fallback \
                 ceiling {DENSE_FALLBACK_MAX_DIM}), so every frequency read off \
                 this result — `first_frequency`, `mode_frequency` — is Undef. \
                 This is a failed solve, not a result with rigid-body modes in \
                 it. Add supports that remove all six rigid-body modes."
            )));
        }
        // α's canonical template VERBATIM (`DiagnosticCode::ShiftAtEigenvalue`'s
        // rustdoc), never a second wording: δ reuses that template, and two
        // drifting messages for one condition is the SPOT violation this file
        // guards against elsewhere. The message does NOT restate the honesty
        // limit `ShiftInvertFailure::ShiftAtEigenvalue` records — this Error can
        // also mean "converged nothing", not ruled out on this path and not
        // observed on it either. Splitting the two causes is #7617's.
        ModalSolveFault::ShiftAtEigenvalue(sigma) => {
            diagnostics.push(
                Diagnostic::error(format!(
                    "E_ShiftAtEigenvalue: the shift sigma = {sigma} lies on an \
                     eigenvalue of the pencil, so K − sigma·B is singular; move \
                     sigma off the eigenvalue"
                ))
                .with_code(DiagnosticCode::ShiftAtEigenvalue),
            );
        }
    }

    // Convergence: a shortfall in the returned count, unverified returned pairs
    // (#7602), or both — `eig.converged` is false iff either holds.
    //
    // Suppressed on a REFUSED solve. A refusal returns no modes at all, so the
    // result is not "partial", and "raise max_iters/tol or lower n_modes" is the
    // wrong remedy for both faults above — it would stand beside the right one
    // and contradict it.
    if fault == ModalSolveFault::None {
        diagnostics.extend(modal_convergence_warning(
            n_modes_out,
            eigen_opts.n_modes,
            eig.residual_check_failures,
        ));
    }

    // Shift provenance (PRD contract clause C5): the returned set is a WINDOW
    // around σ, not the bottom of the spectrum, because some eigenvalue lies
    // between zero and σ and is absent from it. Advisory, not an error —
    // inspecting a band around σ is a legitimate use.
    //
    // σ is named from `eig.shift` — the shift ACTUALLY used, per that field's
    // contract — never from `eigen_opts.sigma`: a caller must not have to infer
    // which σ was applied.
    //
    // The count is OMITTED from α's template. `EigenSolverResult` carries only
    // the C5 BOOLEAN; there is no count field to read, and α's rustdoc records
    // that omitting the count is always correct while including it is correct
    // only on the dense path (the Lanczos path's Cholesky/LU discriminator
    // yields a boolean, not an inertia count). Do not "improve" this into a
    // fabricated number.
    //
    // Suppressed unless there is a result to describe — the rule and its three
    // empty-result channels live in [`shift_window_is_reportable`].
    if shift_window_is_reportable(eig.shift_skipped_modes, fault, frequencies.len()) {
        diagnostics.push(
            Diagnostic::warning(format!(
                "W_ShiftSkippedModes: the shift sigma = {} skipped mode(s) below \
                 it; the result is a window around sigma, not the bottom of the \
                 spectrum",
                eig.shift,
            ))
            .with_code(DiagnosticCode::ShiftSkippedModes),
        );
    }

    ModalCoreResult {
        frequencies,
        eigenvalues,
        phi_free,
        phi_full,
        participation_mass,
        m_free,
        n_nodes,
        converged: eig.converged,
        n_converged: eig.n_converged,
        mass_matrix_norm,
        stiffness_matrix_norm,
        diagnostics,
    }
}

/// Core free-vibration FEA eigensolve over a prebuilt [`ModalMesh`]: a thin
/// composition of [`assemble_modal_km`] (assemble `K` + consistent `M` — the
/// expensive, BC-/`n_modes`-independent step the task-κ warm-state cache reuses)
/// and [`eigensolve_modal`] (free-DOF projection + generalized eigensolve +
/// scatter-back).
///
/// Splitting the two lets the trampoline cache the assembled `(K, M)` across
/// calls that differ only in `n_modes`/BCs (task κ); callers with no cache — the
/// unit tests, and any non-caching path — compose them here and get behaviour
/// bit-identical to the pre-split `solve_modal_core`. See [`assemble_modal_km`]
/// for the P1/P2 assembly and [`eigensolve_modal`] for the `reference_direction`
/// / free-DOF-subspace semantics.
///
/// `#[allow(dead_code)]`: since task κ the production trampoline composes
/// [`assemble_modal_km`] + [`eigensolve_modal`] directly (to thread the cache
/// between them), so this convenience wrapper is exercised only by the
/// `modal_ops` unit tests (which assert the composed path stays bit-identical).
#[allow(dead_code)]
// G-allow: modal::free_vibration ComputeFn pipeline (task #4066, done) — composed assemble+eigensolve wrapper reached only via the fn-pointer registered in compute_targets::register_compute_fns (mod.rs:140), which the orphan audit cannot trace. Exercised by the modal_ops unit tests.
pub(crate) fn solve_modal_core(
    mesh: ModalMesh<'_>,
    density: f64,
    material: &IsotropicElastic,
    reference_direction: [f64; 3],
    bcs: &[DirichletBc],
    eigen_opts: &EigenSolverOptions,
) -> ModalCoreResult {
    let assembly = assemble_modal_km(mesh, density, material);
    eigensolve_modal(&assembly, reference_direction, bcs, eigen_opts)
}

/// Promote a P1 [`BeamMesh`] to a P2 (10-node) tet mesh by inserting
/// edge-midpoint nodes, returning the promoted `(nodes, tets)`.
///
/// Delegates to the shared `assembly::test_support::promote_tets_to_p2` — the
/// single source of truth for P1→P2 promotion (also driving the kernel-side
/// `tests/modal_benchmarks.rs` accuracy gate and the euler P2 buckling test) — so
/// the eval-side P2 modal path and the kernel-side benchmark promote with
/// identical node numbering. The trampoline calls this once and feeds the
/// promoted `(nodes, tets)` into BOTH the Dirichlet BC realization and
/// [`solve_modal_core`] (as a [`ModalMesh::P2`]), so the BC DOF indices and the
/// assembled `K`/`M` node numbering come from a single shared promotion.
fn promote_beam_mesh_to_p2(mesh: &BeamMesh) -> (Vec<[f64; 3]>, Vec<[usize; 10]>) {
    reify_solver_elastic::assembly::test_support::promote_tets_to_p2(&mesh.nodes, &mesh.tets)
}

/// Assemble one global matrix (`K` or `M`) for an `N`-node tet mesh: build each
/// element matrix via `element_matrix` (gathering the element's `N`
/// physical-node coordinates from the connectivity with `std::array::from_fn`),
/// then scatter through the shared `assemble_global_stiffness`.
///
/// Generic over the element node-count `N` so the P1 (`N = 4`) and P2 (`N = 10`)
/// paths share one assembly loop — called twice per order, once for stiffness and
/// once for the consistent mass. `assemble_global_stiffness` treats each element
/// matrix opaquely, so `K` and `M` scatter through the identical path; the only
/// per-call difference is the `element_matrix` kernel. This collapses the former
/// `assemble_p1_k_m` / `assemble_p2_k_m` (four near-identical assembly blocks)
/// into a single source of truth, so the K and M loops cannot diverge.
fn assemble_global_matrix<const N: usize>(
    nodes: &[[f64; 3]],
    tets: &[[usize; N]],
    element_matrix: impl Fn(&[[f64; 3]; N]) -> ElementStiffness,
) -> SparseRowMat<usize, f64> {
    let elems: Vec<ElementStiffness> = tets
        .iter()
        .map(|tet| {
            let phys: [[f64; 3]; N] = std::array::from_fn(|i| nodes[tet[i]]);
            element_matrix(&phys)
        })
        .collect();
    let assembly: Vec<AssemblyElement<'_>> = tets
        .iter()
        .zip(elems.iter())
        .enumerate()
        .map(|(id, (conn, k_e))| AssemblyElement {
            id,
            connectivity: conn,
            k_e,
        })
        .collect();
    assemble_global_stiffness(nodes.len(), &assembly, AssemblyMode::Deterministic)
}

/// Extract the free×free submatrix of `full` over the non-Dirichlet DOFs.
///
/// `free_of_full[g]` maps full DOF `g` to its free-subspace index, or
/// `usize::MAX` if `g` is constrained. This is the Dirichlet-only specialization
/// of `buckling_kernel`'s `project_with_expansion`: every free DOF expands to
/// itself with weight 1.0 and every constrained DOF to nothing. `faer`'s
/// `try_new_from_triplets` sums duplicate triplets, preserving CSR invariants.
fn project_free(
    full: &SparseRowMat<usize, f64>,
    free_of_full: &[usize],
    n_free: usize,
) -> SparseRowMat<usize, f64> {
    let sym = full.symbolic();
    let mut trips: Vec<Triplet<usize, usize, f64>> = Vec::new();
    for g_row in 0..full.nrows() {
        let r = free_of_full[g_row];
        if r == usize::MAX {
            continue;
        }
        let cols = sym.col_idx_of_row_raw(g_row);
        let vals = full.val_of_row(g_row);
        for (col_raw, &val) in cols.iter().zip(vals.iter()) {
            let c = free_of_full[*col_raw];
            if c == usize::MAX || val == 0.0 {
                continue;
            }
            trips.push(Triplet::new(r, c, val));
        }
    }
    SparseRowMat::try_new_from_triplets(n_free, n_free, &trips)
        .expect("free-DOF submatrix construction must not violate CSR invariants")
}

/// Sparse matvec `M · v` over the free×free mass matrix (CSR row dot products).
///
/// The reusable mass-metric primitive: the generalized mass `φᵀMφ` (step 6
/// normalization) and the participation factor `φᵀMd` (step 8) are both
/// `dot(·, M··)`.
fn m_matvec(m: &SparseRowMat<usize, f64>, v: &[f64]) -> Vec<f64> {
    let sym = m.symbolic();
    let mut out = vec![0.0_f64; m.nrows()];
    for (r, out_r) in out.iter_mut().enumerate() {
        let cols = sym.col_idx_of_row_raw(r);
        let vals = m.val_of_row(r);
        let mut acc = 0.0_f64;
        for (col_raw, &val) in cols.iter().zip(vals.iter()) {
            acc += val * v[*col_raw];
        }
        *out_r = acc;
    }
    out
}

/// Frobenius norm `‖A‖_F = √(Σ_ij a_ij²)` of a sparse matrix (sum of squares
/// over the stored nonzeros). Feeds the `ModalResult.{mass,stiffness}_matrix_norm`
/// conditioning diagnostics. Explicit zeros stored in the CSR contribute 0, so
/// the result is independent of structural-zero bookkeeping.
fn frobenius_norm(a: &SparseRowMat<usize, f64>) -> f64 {
    let mut sum_sq = 0.0_f64;
    for r in 0..a.nrows() {
        for &val in a.val_of_row(r) {
            sum_sq += val * val;
        }
    }
    sum_sq.sqrt()
}

/// Count the stored nonzeros of a CSR matrix (sum of per-row stored entries).
/// Used to size the donated warm state (`ModalAnalysisCache::estimated_size_bytes`)
/// for pool budgeting + `cost_per_byte`. Uses the same `val_of_row` row walk as
/// [`frobenius_norm`], so it counts exactly the entries the cache retains.
fn csr_nnz(a: &SparseRowMat<usize, f64>) -> usize {
    (0..a.nrows()).map(|r| a.val_of_row(r).len()).sum()
}

/// Reorder `items` so that result position `i` holds the original
/// `items[order[i]]`, moving elements out (no deep clone) via `std::mem::take`.
/// `order` must be a permutation of `0..items.len()` (each index used exactly
/// once) — guaranteed by the sort that produces it — so no element is taken
/// twice. Applies the ascending-frequency sort across `solve_modal_core`'s
/// parallel per-mode arrays in lockstep.
fn permute_by<T: Default>(mut items: Vec<T>, order: &[usize]) -> Vec<T> {
    order
        .iter()
        .map(|&i| std::mem::take(&mut items[i]))
        .collect()
}

/// Compute the permutation that reorders `frequencies` ascending, for
/// [`permute_by`] to apply in lockstep across `eigensolve_modal`'s five
/// per-mode arrays (frequencies, eigenvalues, participation_mass, phi_free,
/// phi_full).
///
/// Fail-closed: a non-finite frequency would otherwise poison `partial_cmp`
/// (`None` → `unwrap_or(Ordering::Equal)` silently treats NaN as
/// equal-to-everything), scrambling the very ascending-frequency order this
/// resort exists to guarantee. On non-finite input this emits a WARN and
/// returns `None` — the signal for the caller to skip the resort entirely
/// and keep the eigensolver's own ascending-|λ| order instead.
fn frequency_ascending_order(frequencies: &[f64]) -> Option<Vec<usize>> {
    if frequencies.iter().any(|f| !f.is_finite()) {
        tracing::warn!(
            target: "reify_eval::modal_ops",
            reason = "non_finite_frequency",
            n_modes = frequencies.len(),
            "Modal frequency-ascending resort skipped: encountered non-finite \
             frequency (likely upstream pathology in the eigensolve); \
             preserving the eigensolver's ascending-|λ| order to avoid \
             silently scrambling the mode ordering"
        );
        return None;
    }

    let mut order: Vec<usize> = (0..frequencies.len()).collect();
    order.sort_by(|&a, &b| {
        frequencies[a]
            .partial_cmp(&frequencies[b])
            .unwrap_or(std::cmp::Ordering::Equal) // nan-safe:allow — all frequencies finite here (non-finite → early return None above at :691)
    });
    Some(order)
}

/// The [`ModalCoreResult::diagnostics`] entry pushed when
/// [`frequency_ascending_order`] fail-closes (returns `None`) on a
/// non-finite frequency. That function only emits a transient
/// `tracing::warn!`, which a caller inspecting the returned
/// `ModalCoreResult` would never see — a NaN angular frequency does not trip
/// `is_rigid_body_mode` (NaN comparisons are always `false`), and the
/// convergence diagnostic is unrelated, so without this the pathology would
/// surface nowhere in the structured result (suggestion 1 / robustness).
fn non_finite_frequency_diagnostic(n_modes: usize) -> Diagnostic {
    Diagnostic::warning(format!(
        "W_ModalNonFiniteFrequency: encountered a non-finite (NaN/±∞) \
         frequency among the {n_modes} solved modes; the ascending-frequency \
         resort was skipped and the eigensolver's raw ascending-|λ| order was \
         preserved instead. This indicates a numerical pathology upstream of \
         the eigensolve (e.g. an ill-conditioned or non-PSD stiffness/mass \
         assembly) — treat this result's mode ordering as unverified."
    ))
}

/// The [`ModalCoreResult::diagnostics`] entry pushed for a per-mode `ω ≈ 0`, one
/// mode at a time.
///
/// Extracted from the loop in [`eigensolve_modal`] so the exact rendering can be
/// asserted DIRECTLY, without a test having to reproduce a spurious eigenvalue
/// numerically — the σ ≠ 0 case below is reachable only through a near-singular
/// `K − σM`, which is not a thing a deterministic test should have to conjure.
///
/// ONE format template, never two `format!` arms for one condition: two
/// templates drift, which is the SPOT violation this file guards against
/// elsewhere.
///
/// At σ ≠ 0 a shift clause is APPENDED — one template with an optional part,
/// the same discipline α mandates for `W_ShiftSkippedModes`. A near-zero mode
/// at a shifted solve is more likely a spurious artifact of a near-singular
/// `K − σM` than a rigid-body mode of the model, so the remedy is to move σ,
/// not to add supports. Without the clause this warning sends the author to fix
/// the one thing that is not broken.
///
/// The σ = 0 rendering is today's, BYTE FOR BYTE — every existing caller and
/// assertion keyed on this message reads the unshifted path — so the
/// `W_ModalRigidBodyMode:` prefix (a consumer grouping key, and the anchor for
/// β's negative assertions), the `{omega:.3e}` / `{tol:.1e}` formats and the
/// clause order all stay put. No [`DiagnosticCode`] is attached and the severity
/// stays `Warning`: this is not one of α's three codes, and inventing a fourth
/// is out of scope.
///
/// `sigma` is the shift ACTUALLY USED — [`EigenSolverResult::shift`], never the
/// requested [`EigenSolverOptions::sigma`]. Same rule, and for the same reason,
/// as `W_ShiftSkippedModes` in [`eigensolve_modal`]: both diagnostics name a σ
/// to an author who is being told to move it, so a path that did not honor the
/// requested shift must name the one it solved at rather than the one it was
/// handed.
fn rigid_body_mode_diagnostic(mode_index: usize, omega: f64, tol: f64, sigma: f64) -> Diagnostic {
    let shift_note = if sigma == 0.0 {
        String::new()
    } else {
        format!(
            " A non-zero spectral shift sigma = {sigma} was applied; at a \
             shifted solve a near-zero mode is more likely a spurious artifact \
             of a near-singular K − sigma·M than a rigid-body mode of the \
             model, so move sigma before adding supports."
        )
    };
    Diagnostic::warning(format!(
        "W_ModalRigidBodyMode: mode {mode_index} has near-zero angular frequency \
         ω = {omega:.3e} rad/s (≤ {tol:.1e}); the model \
         may be under-constrained (rigid-body or spurious mode).{shift_note}"
    ))
}

/// Whether a `W_ShiftSkippedModes` window claim would describe a result that
/// EXISTS.
///
/// "The returned set is a window around σ" is a statement ABOUT a returned mode
/// set, so an empty one makes it confidently wrong — and the C5 flag alone does
/// not exclude that, because two of the three ways a shifted solve can come back
/// empty carry `shift_skipped_modes == true`:
///
/// * the REFUSAL (`ShiftAtEigenvalue`) and the over-ceiling degenerate return,
///   both via `conservative_shift_provenance(σ)`: no spectrum was computed, so
///   C5 forbids establishing `false`. Both are faults, and both are suppressed
///   here by `fault == None` alone;
/// * a solve that CONVERGED NOTHING. Today `try_solve_eigen_shift_invert`
///   folds that into the refusal — `shift_is_numerically_singular` returns
///   `true` for an empty eigenvalue list, so the σ≠0 branch never returns `Ok`
///   with no eigenpairs (MEASURED: every starved shifted solve reachable from
///   `eigensolve_modal` arrives carrying `E_ShiftAtEigenvalue`). So the
///   emptiness test is NOT load-bearing today.
///
/// It is kept anyway because the fault test is a PROXY for the property, and a
/// proxy maintained in another crate is the kind that breaks silently: #7617 is
/// chartered to split `ShiftAtEigenvalue`'s two causes, and a "converged
/// nothing" outcome that stops being a refusal makes `fault == None` with an
/// empty result live. Keying on the property directly costs one comparison and
/// cannot be invalidated from outside this function.
///
/// Deliberately NOT gated on σ: at σ ≠ 0 below λ₁ the flag is ESTABLISHED
/// `false` by a successful Cholesky, which is the case a `σ != 0.0` test would
/// get wrong.
fn shift_window_is_reportable(
    shift_skipped_modes: bool,
    fault: ModalSolveFault,
    n_modes_returned: usize,
) -> bool {
    shift_skipped_modes && fault == ModalSolveFault::None && n_modes_returned > 0
}

/// Largest `n_free` for which a SINGULAR `K_free` is still routed to the dense
/// generalized solver rather than degenerating to "no modes".
///
/// [`solve_eigen_dense`] densifies the problem: it allocates four `n × n`
/// `faer::Mat<f64>`s plus three `Col`s, i.e. ≈ `32·n²` bytes, and its QZ costs
/// `O(n³)`. At 1024 that is ≈ 34 MB and a few seconds — an acceptable price for
/// turning an under-constrained model into a graceful `W_ModalRigidBodyMode`
/// result. 2048 (≈ 134 MB) is the upper end of what is defensible; beyond that
/// the "fallback" becomes strictly worse than the panic it replaces (a 25 345-DOF
/// singular system would need ≈ 20.6 GB — a guaranteed OOM).
///
/// This ceiling gates ONLY the singular fallback. An SPD `K_free` never reaches
/// it (the shift-invert path succeeds and returns first), and the small-model
/// regime `n ≤ max(64, 2·n_modes)` already goes dense by design, so no
/// well-posed model changes behaviour because of this constant.
const DENSE_FALLBACK_MAX_DIM: usize = 1024;

/// What [`solve_generalized_eigen`] produced, plus the one fact the caller
/// cannot recover from an [`EigenSolverResult`] alone.
struct GeneralizedEigenOutcome {
    result: EigenSolverResult,
    fault: ModalSolveFault,
}

/// Why `GeneralizedEigenOutcome::result` carries no eigenpairs, when it carries
/// none.
///
/// A sum type rather than one carrier per fault: the faults are mutually
/// exclusive by construction and each names a DIFFERENT remedy, so a shape that
/// can hold two at once can also hand an author two contradicting remedies.
/// Stated structurally here, the exclusion needs no comment to hold, and a
/// fault added later breaks every consumer's match instead of silently widening
/// a matrix of flags. [`ShiftInvertFailure`] keeps the same discipline one level
/// down; this is that channel carried up rather than flattened on arrival.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ModalSolveFault {
    /// The eigensolve ran. `result` carries whatever spectrum it found, which
    /// may still be partial (`converged: false`).
    None,
    /// `K_free` was singular AND `n_free` exceeded [`DENSE_FALLBACK_MAX_DIM`],
    /// so densifying was unaffordable. Remedy: add supports.
    ///
    /// Carried out of band because an empty `result` is otherwise
    /// indistinguishable from a converge-to-zero failure, and the rigid-body
    /// diagnostic loop in [`eigensolve_modal`] has no modes left to inspect.
    SingularKOverCeiling,
    /// The shifted solve REFUSED the requested σ: `K − σM` is singular there, so
    /// shift-invert had no operator to apply. Remedy: move σ.
    ///
    /// See [`ShiftInvertFailure::ShiftAtEigenvalue`] for why this fault and
    /// `SingularKOverCeiling` must not be merged.
    ShiftAtEigenvalue(f64),
}

/// Solve the generalized symmetric eigenproblem `K_free φ = λ M_free φ`,
/// returning eigenvalues ascending by |λ| with column-major eigenvectors.
///
/// Dispatches to the dense path directly in the small regime instead of always
/// going through the shift-invert wrapper, which unconditionally Cholesky-factors
/// `K` up front and would panic on a singular / near-singular `K_free` (e.g. an
/// unconstrained fixture's rigid-body modes). The dense-regime predicate
/// `n ≤ max(64, 2·n_modes)` mirrors the wrapper's own internal dense-fallback
/// threshold, so the numerical path is identical to what the wrapper would pick —
/// minus the premature factorization. Larger constrained problems (`K_free` SPD
/// after BCs) take the shift-invert Lanczos path (design_decision #4).
///
/// # Singular `K_free` is measured, not predicted
///
/// Above the small regime this calls [`try_solve_eigen_shift_invert`], whose
/// `Err(KNotSpd)` means EXACTLY "`K` is not SPD" — the non-positive-pivot arm of faer's
/// Cholesky error, with a resource failure (out of memory / index overflow)
/// panicking there rather than arriving here disguised as an under-constrained
/// model. That is a direct measurement, so the
/// ≥6-but-rank-deficient edge this function's doc previously deferred as a
/// follow-up is now CLOSED — and closed at zero cost, because the `try_` variant
/// factors `K` once and reuses that factorization on the healthy path. A
/// well-posed model therefore pays nothing: same call, same factorization, same
/// numbers.
///
/// `Err(KNotSpd)` is not confined to σ = 0: with a non-identity mass and σ above a
/// mode, `K_free − σM_free` is indefinite and the solver runs in the `K` inner
/// product, so it measures `K_free` there too — a singular `K_free` with σ above
/// its rigid-body modes arrives here the same way.
///
/// On `Err(KNotSpd)` the model is genuinely under-constrained and the response is size-
/// dependent: at or below [`DENSE_FALLBACK_MAX_DIM`] the dense generalized solver
/// tolerates the singular `K_free` and the rigid modes come back as `ω ≈ 0`,
/// which [`eigensolve_modal`]'s `RIGID_BODY_OMEGA_TOL` loop turns into
/// `W_ModalRigidBodyMode` warnings. Above it, densifying would be a resource bomb
/// (see the constant), so the result degenerates to no eigenpairs with
/// `converged: false` and `ModalSolveFault::SingularKOverCeiling`, and the caller emits
/// the explanatory diagnostics — a `W_ModalRigidBodyMode` Warning naming the
/// ceiling AND an `E_ModalNoModesComputed` **Error**, because unlike every other
/// rigid-body warning this outcome has no frequencies in it at all and would
/// otherwise reach the author as a silent `Undef` cell.
///
/// `force_dense` is the caller's CHEAP FAST PATH for the common no-supports error
/// (constrained DOFs < 6, which cannot possibly remove a 6-dimensional null
/// space): it skips a factorization attempt already known to fail. It is no
/// longer load-bearing for panic-safety — the `try_` call is. Note that it is
/// routed through the SAME ceiling, which also closes a pre-existing hazard for
/// free: before task 6663, a no-supports model on a large mesh set `force_dense`
/// and walked straight into the dense allocation described above.
fn solve_generalized_eigen(
    k_free: &SparseRowMat<usize, f64>,
    m_free: &SparseRowMat<usize, f64>,
    opts: EigenSolverOptions,
    force_dense: bool,
) -> GeneralizedEigenOutcome {
    let n = k_free.nrows();

    // Small-model regime: dense by design and cheap, whatever K looks like.
    if n <= 64_usize.max(2 * opts.n_modes) {
        return GeneralizedEigenOutcome {
            result: solve_eigen_dense(k_free, m_free, opts),
            fault: ModalSolveFault::None,
        };
    }

    // Well-posed models: shift-invert Lanczos, exactly as before. The failure
    // channel is TYPED, and each arm is routed on its own meaning rather than
    // collapsed. A resource failure inside the factorization panics there
    // instead of arriving here, so the under-constrained branch below is never
    // reached by an allocation problem.
    if !force_dense {
        match try_solve_eigen_shift_invert(k_free, m_free, opts.clone()) {
            Ok(result) => {
                return GeneralizedEigenOutcome {
                    result,
                    fault: ModalSolveFault::None,
                };
            }
            // K is not SPD — measured at σ = 0, or at σ ≠ 0 when M ≠ cI and σ
            // lies above a mode: fall through to the under-constrained branch
            // below, exactly as the former `None` did.
            Err(ShiftInvertFailure::KNotSpd) => {}
            // REACHABLE from ordinary `.ri` input — `ModalOptions` declares
            // `param shift_frequency : Frequency = 0Hz` unconstrained, so any f
            // whose (2π·f)² lands on an eigenvalue reaches here. It was inert
            // only while the Lanczos path IGNORED σ; β (#7259) made σ live
            // there, so this arm is live too.
            // `shift_landing_on_an_eigenvalue_is_returned_not_panicked` walks
            // the trace link by link.
            //
            // Returned as its own fault, never repaired: no re-solve at a nudged
            // σ and no silent substitution of σ = 0. Automatic perturbation is
            // the class this PRD exists to close
            // (`shift_is_numerically_singular`'s rustdoc carries the rule).
            Err(ShiftInvertFailure::ShiftAtEigenvalue { sigma }) => {
                return GeneralizedEigenOutcome {
                    result: EigenSolverResult {
                        eigenvalues: Vec::new(),
                        eigenvectors: faer::Mat::<f64>::zeros(n, 0),
                        n_converged: 0,
                        converged: false,
                        residual_check_failures: 0,
                        shift: sigma,
                        // Nothing was factored and no spectrum was computed, so
                        // C5 forbids ESTABLISHING `false` here — the same
                        // argument the over-ceiling degenerate site below makes,
                        // for the same reason.
                        shift_skipped_modes: conservative_shift_provenance(sigma),
                    },
                    fault: ModalSolveFault::ShiftAtEigenvalue(sigma),
                };
            }
        }
    }

    // Under-constrained: degrade gracefully if that is affordable, degenerately
    // if it is not.
    if n <= DENSE_FALLBACK_MAX_DIM {
        GeneralizedEigenOutcome {
            result: solve_eigen_dense(k_free, m_free, opts),
            fault: ModalSolveFault::None,
        }
    } else {
        GeneralizedEigenOutcome {
            result: EigenSolverResult {
                eigenvalues: Vec::new(),
                eigenvectors: faer::Mat::<f64>::zeros(n, 0),
                n_converged: 0,
                converged: false,
                residual_check_failures: 0,
                shift: opts.sigma,
                // No spectrum was computed at all here, so `false` cannot be
                // ESTABLISHED and C5 forbids assuming it.  The rule itself lives
                // in the solver crate (SPOT) — writing it out here too is how
                // this copy and the solver's own drift apart.
                //
                // This is the CONSERVATIVE form, and correctly so: the sparse
                // shift-invert path establishes a real answer from which
                // factorization of `K − σB` succeeded, but this branch factored
                // nothing and computed nothing, so it has no such evidence.
                shift_skipped_modes: conservative_shift_provenance(opts.sigma),
            },
            fault: ModalSolveFault::SingularKOverCeiling,
        }
    }
}

// ---------------------------------------------------------------------------
// Trampoline density guard (E_ModalNoMassMatrix)
// ---------------------------------------------------------------------------

/// Extract the material's mass density (kg/m³) for the consistent mass matrix,
/// or short-circuit to a degenerate result.
///
/// The trampoline's first guard. The consistent mass matrix is
/// `M = ∫ ρ NᵀN dV` — it cannot be assembled without a positive mass density,
/// and the generalized eigenproblem `K φ = λ M φ` is undefined with no `M`. So a
/// material that carries no usable `density` (field missing, not a scalar, or
/// ≤ 0) must NOT reach mesh assembly / eigensolve.
///
/// Returns `Ok(density)` for a positive `density` scalar (expected dimension
/// `MASS_DENSITY`; read in SI = kg/m³). Otherwise returns `Err(outcome)`, where
/// `outcome` is a [`ComputeOutcome::Completed`] carrying an `E_ModalNoMassMatrix`
/// `Error` diagnostic and a degenerate empty-modes `ModalResult` — the
/// trampoline forwards this verbatim (step 14). Message-based diagnostic
/// (`code: None`) per design_decision #6.
///
/// The dimension tag is intentionally NOT asserted here (the guard predicate is
/// "missing or ≤ 0", mirroring buckling's permissive `Scalar { si_value, .. }`
/// material reads in `compute_targets::buckling::extract_material`): a
/// wrong-dimension density is an upstream type-checker concern, not a runtime
/// modal one. `NaN` fails `> 0.0` and is therefore rejected as well.
///
/// `clippy::result_large_err` is allowed: the `Err` carries a [`ComputeOutcome`]
/// that the trampoline returns by value and consumes immediately (the whole
/// compute contract traffics in by-value `ComputeOutcome`), so boxing this
/// transient guard result would add an allocation for no benefit. `dead_code`
/// until the step-14 trampoline consumes it; until then only the step-11 unit
/// test calls it.
#[allow(clippy::result_large_err)]
fn extract_density_or_degenerate(material: &Value) -> Result<f64, ComputeOutcome> {
    // Marshal the material density into Option<f64>, keeping the existing
    // Scalar-only + positivity predicate (modal's own "no usable density" guard;
    // `> 0.0` also rejects NaN). Then delegate to the shared rung-walk so the
    // explicit→material ladder is defined in exactly one place (task 4470).
    let material_density = if let Value::StructureInstance(data) = material
        && let Some(Value::Scalar { si_value, .. }) = data.fields.get("density")
        && *si_value > 0.0
    {
        Some(*si_value)
    } else {
        None
    };
    // modal has no explicit density arg; only the material rung is in play
    match resolve_density_strict(None, material_density) {
        Some((rho, _)) => Ok(rho),
        None => Err(no_mass_matrix_outcome()),
    }
}

/// Build the degenerate short-circuit outcome for a missing / non-positive mass
/// density: an `E_ModalNoMassMatrix` `Error` diagnostic plus an empty-modes
/// `ModalResult` (no eigenproblem was solved).
fn no_mass_matrix_outcome() -> ComputeOutcome {
    let diagnostic = Diagnostic::error(
        "E_ModalNoMassMatrix: the material carries no positive mass density \
         (`density` missing or ≤ 0), so the consistent mass matrix M cannot be \
         assembled and the free-vibration eigenproblem Kφ = λMφ is undefined; \
         returning an empty modal result.",
    );
    ComputeOutcome::Completed {
        result: degenerate_modal_result(),
        new_warm_state: None,
        cost_per_byte: None,
        diagnostics: vec![diagnostic],
        structured_detail: vec![],
    }
}

/// The runtime type name of a material value, for a diagnostic's subject.
///
/// A non-`StructureInstance` value cannot carry one, so a stable placeholder
/// stands in rather than the message silently losing its subject — a diagnostic
/// that names nothing is barely better than no diagnostic at all.
fn material_type_name(val: &Value) -> &str {
    match val {
        Value::StructureInstance(data) => data.type_name.as_str(),
        _ => "<non-structure material value>",
    }
}

/// Build the degenerate short-circuit outcome for a `MaterialDamping` solve over
/// a material that does not conform to `trait Damped` (task #6878, PRD leaf β
/// §C6): an `E_ModalDampingMaterialNotDamped` `Error` diagnostic plus an
/// empty-modes `ModalResult`.
///
/// Fourth member of this file's eval-time-precondition-failure family, copying
/// [`no_mass_matrix_outcome`]'s shape exactly (message-prefix code, degenerate
/// result value, `new_warm_state: None`, `cost_per_byte: None`, empty
/// `structured_detail`, short-circuit return placed before the expensive work).
///
/// THE EMPTY RESULT IS THE POINT, not a side effect. B8's normative wording is
/// "eval error naming the material; NOT `damping_ratio = 0`". Returning valid
/// frequencies alongside the Error would still put a literal `damping_ratio = 0`
/// on the author's result surface — the exact artifact the signal forbids — and a
/// downstream consumer reading `ModalResult` without inspecting the diagnostics
/// channel would be right back in the silent-zero shape. The cost is losing the
/// frequencies for a solve the author explicitly mis-configured; that is the
/// intended pressure toward the one-line fix the message names.
fn material_not_damped_outcome(material_type_name: &str) -> ComputeOutcome {
    let diagnostic = Diagnostic::error(format!(
        "E_ModalDampingMaterialNotDamped: the material `{material_type_name}` \
         carries no usable hysteretic loss factor (`loss_factor` missing, \
         non-numeric, negative or non-finite), but \
         `ModalOptions.damping = MaterialDamping(...)` selects the \
         modal-strain-energy value source ζ_i = ½·(Σ_e η_e·SE_e)/(Σ_e SE_e), \
         which REQUIRES a per-material η. Fix it one of three ways: (1) conform \
         the material to `DampedMaterial` — `structure def \
         {material_type_name} : DampedMaterial + Visual {{ … param loss_factor \
         : Real = <η> }}` in the style of \
         crates/reify-compiler/stdlib/materials_fea.ri; (2) use one of the \
         conforming stdlib presets, which already declare a `loss_factor`; or \
         (3) switch the descriptor to `RayleighDamping(alpha, beta)` or \
         `NoDamping()`, neither of which needs one. An EMPTY modal result is \
         returned rather than modes carrying `damping_ratio = 0`, because a \
         silent zero would be indistinguishable from a genuinely undamped model."
    ));
    ComputeOutcome::Completed {
        result: degenerate_modal_result(),
        new_warm_state: None,
        cost_per_byte: None,
        diagnostics: vec![diagnostic],
        structured_detail: vec![],
    }
}

/// Returns the topology `Value` to embed in a ModalResult.
///
/// Today the modal solver synthesizes a beam mesh with no B-rep attribution,
/// so this always returns `Value::Undef` — the honest signal for R3b that no
/// attributed topology is available. When an attributed realized `VolumeMesh`
/// with per-face normals is threaded through the modal path (R3b/follow-up),
/// this becomes `CarriedTopology::from_realized_mesh(...).to_value()`.
fn build_modal_topology_value() -> Value {
    // R3a scope boundary: no attributed mesh on the synthetic-beam path.
    // Real population deferred to R3b follow-up per task 4654 design decision.
    Value::Undef
}

/// Opaque `Part` placeholder — a zero-field `StructureInstance` whose
/// `type_name` is `"Part"`.  Every production producer of a modal `.part`
/// field emits this value until `.part` converges on the analysed body's
/// `GeometryHandleRef` join key; that convergence is owned by #7097.
/// `StructureTypeId(u32::MAX)` is the registry-free sentinel, mirroring the
/// other degenerate builders in this file.
fn placeholder_part() -> Value {
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "Part".to_string(),
        version: 1,
        fields: PersistentMap::default(),
    }))
}

/// Build a degenerate `ModalResult` `Value::StructureInstance`: an empty `modes`
/// list and zeroed matrix norms — the result returned when the modal solve is
/// short-circuited (no mass matrix). Shaped to the α structure-def (6 fields,
/// `modal_analysis.ri`); the trait-typed `damping` field is left `Value::Undef`
/// (the tet-result convention for unpopulated fields, cf. buckling's
/// `pre_stress`), and `StructureTypeId(u32::MAX)` is the registry-free sentinel.
fn degenerate_modal_result() -> Value {
    let fields: PersistentMap<String, Value> = [
        ("part".to_string(), placeholder_part()),
        ("modes".to_string(), Value::List(Vec::new())),
        ("boundary_conditions".to_string(), Value::List(Vec::new())),
        ("damping".to_string(), Value::Undef),
        ("mass_matrix_norm".to_string(), Value::Real(0.0)),
        ("stiffness_matrix_norm".to_string(), Value::Real(0.0)),
        ("topology".to_string(), Value::Undef),
    ]
    .into_iter()
    .collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "ModalResult".to_string(),
        version: 1,
        fields,
    }))
}

// ---------------------------------------------------------------------------
// Trampoline (modal::free_vibration)
// ---------------------------------------------------------------------------

/// Warm-state payload donated by the modal trampoline (task κ): the cache key
/// plus the expensive assembled `(K, M)` it certifies. Recovered on the next
/// invocation via `downcast_ref` and reused only when the incoming request's
/// [`ModalCacheKey`] matches — i.e. the cached assembly is still valid for the
/// new (geometry, material, element_order).
#[derive(Clone)]
pub(crate) struct ModalAnalysisCache {
    /// The `(K, M)`-determining inputs the cached `assembly` was built for.
    pub(crate) key: ModalCacheKey,
    /// The assembled stiffness/mass (+ norms, node count) to amortize.
    pub(crate) assembly: ModalAssembly,
}

impl ModalAnalysisCache {
    /// Estimated retained size of this cache in bytes: the CSR payload of the
    /// assembled `K` and `M` (one `usize` column index + one `f64` value per
    /// stored nonzero) plus the flat `ModalCacheKey`. Drives both the
    /// [`OpaqueState`] size hint (pool LRU budgeting) and the donated
    /// `cost_per_byte` — a bigger cached `(K, M)` is pricier to retain. Always
    /// ≥ `size_of::<ModalCacheKey>() > 0`, so the `cost_per_byte` reciprocal is
    /// well-defined for any real assembly.
    fn estimated_size_bytes(&self) -> usize {
        let per_nz = std::mem::size_of::<usize>() + std::mem::size_of::<f64>();
        let nnz = csr_nnz(&self.assembly.k_full) + csr_nnz(&self.assembly.m_full);
        nnz * per_nz + std::mem::size_of::<ModalCacheKey>()
    }

    /// Wrap this cache in an [`OpaqueState`] for donation to the warm-state
    /// pool, sized by [`estimated_size_bytes`](Self::estimated_size_bytes) so
    /// the pool's LRU budget accounts for the assembled `(K, M)` it holds.
    ///
    /// Returns that `size_bytes` alongside the state so the caller can derive
    /// `cost_per_byte` from the same measurement — the CSR payload is walked
    /// exactly once per donation instead of again inside this method.
    fn into_opaque_state(self) -> (OpaqueState, usize) {
        let size = self.estimated_size_bytes();
        (OpaqueState::new(self, size), size)
    }
}

/// The stdlib fn [`run_modal_analysis`] implements, named in its decode
/// diagnostics.
const MODAL_ANALYSIS: &str = "modal_analysis";

/// Result of the in-crate modal core [`run_modal_analysis`]: the engine-facing
/// [`ComputeOutcome`] plus a white-box `reused_assembly` flag the unit tests
/// assert cache amortization against (the public `ComputeFn` returns only the
/// outcome).
pub(crate) struct ModalTrampolineRun {
    /// The compute outcome the public trampoline returns.
    pub(crate) outcome: ComputeOutcome,
    /// `true` iff this run reused a cached [`ModalAnalysisCache`] assembly rather
    /// than assembling `(K, M)` fresh. Observable only in-crate (amortization
    /// tests); the public `ComputeFn` discards it, hence `allow(dead_code)`.
    #[allow(dead_code)]
    pub(crate) reused_assembly: bool,
}

impl ModalTrampolineRun {
    /// The run that fails `modal_analysis` on a decode error.
    fn decode_failed(err: InputDecodeError) -> Self {
        Self {
            outcome: err.into_failed(MODAL_ANALYSIS),
            reused_assembly: false,
        }
    }
}

/// In-crate modal core behind [`solve_modal_analysis_trampoline`], adding the
/// task-κ warm-state cache — reuse the assembled `(K, M)` across calls whose
/// [`ModalCacheKey`] matches — on top of the assemble → eigensolve → shape
/// pipeline. Returns a [`ModalTrampolineRun`] so in-crate tests can also observe
/// whether the assembly was reused; the public trampoline takes only `.outcome`.
///
/// `@optimized("modal::free_vibration")` core for `fn modal_analysis`
/// (task ζ). Receives the five flat `value_inputs` matching the fn signature:
///
/// ```text
/// [0] material : ElasticMaterial  (StructureInstance — youngs_modulus, poisson_ratio, density)
/// [1] length   : Length           (Scalar { LENGTH })
/// [2] width    : Length           (Scalar { LENGTH })
/// [3] height   : Length           (Scalar { LENGTH })
/// [4] options  : ModalOptions     (StructureInstance — n_modes/tol/max_iters/
///                                  shift_frequency/damping/reference_direction/
///                                  boundary_conditions)
/// ```
///
/// Reconstructs the beam mesh from length/width/height (no Part→trampoline
/// geometry channel — the same deviation `solve_buckling` documents,
/// design_decision #1), realizes the Dirichlet BCs from the `boundary_conditions`
/// faces, runs [`solve_modal_core`], and shapes a `ModalResult`
/// `Value::StructureInstance` (6 fields, α struct-def; `StructureTypeId(u32::MAX)`
/// sentinel). Each mode is a `Mode` StructureInstance `{ frequency: Scalar<Frequency>(Hz),
/// shape: List<Vector3<Dimensionless>>, participation_mass: Real, damping_ratio: Real }`,
/// where `damping_ratio` is the COMPOSED ratio
/// `ζ_i = ζ_material + (α + β·ω_i²)/(2·ω_i)` (task #6878) — summed, and floored
/// near ω = 0, by `total_damping_ratio`, whose doc owns both semantics. It is 0
/// for `NoDamping`, and reduces to the plain Rayleigh ratio for every pre-#6878
/// descriptor (`ζ_material == 0`).
/// `Mode.shape` is the mass-normalized eigenvector reshaped
/// from `phi_full` (length `3·n_nodes`) into `n_nodes` per-node `Vector3`,
/// `(0,0,0)` at every Dirichlet-constrained node.
///
/// A material with no positive `density` short-circuits to a degenerate
/// empty-modes result plus an `E_ModalNoMassMatrix` Error (the
/// [`extract_density_or_degenerate`] guard) — no mesh / eigensolve runs.
// G-allow: modal::free_vibration ComputeFn entry point (task #4066, done) — reached only via the fn-pointer registered in compute_targets::register_compute_fns (mod.rs:140), which the orphan audit cannot trace. Wired + tested in this file.
pub(crate) fn run_modal_analysis(
    value_inputs: &[Value],
    prior_warm_state: Option<&OpaqueState>,
    cancellation: &CancellationHandle,
) -> ModalTrampolineRun {
    // ── (0) cancellation checkpoint: on entry, before any mesh/assembly work ──
    // Coarse cooperative cancellation (CN-contract §2 / PRD §6): poll at the two
    // natural checkpoints — here on entry, and again after assembly/recovery just
    // before the eigensolve (the costly step). Finer per-Lanczos-restart
    // granularity would need a cancellation hook on reify-solver-elastic's
    // `solve_eigen_shift_invert` (3-arg, no callback) — out of scope, owned by the
    // buckling-eigensolver PRD; coarse polling satisfies CN-contract §2 / PRD §6.
    if cancellation.is_cancelled() {
        return ModalTrampolineRun {
            outcome: ComputeOutcome::Cancelled,
            reused_assembly: false,
        };
    }

    // ── (1) density guard — no M without a positive density (short-circuit) ──
    // The guard's degenerate outcome already carries new_warm_state = None, so a
    // missing density neither reuses nor donates a cache (reused_assembly = false).
    let density = match extract_density_or_degenerate(&value_inputs[0]) {
        Ok(d) => d,
        Err(outcome) => {
            return ModalTrampolineRun {
                outcome,
                reused_assembly: false,
            };
        }
    };

    // ── (1b) the damping plan, INCLUDING its conformance rejection ───────────
    // Task #6878, PRD leaf β §C6. `modal_analysis(material : ElasticMaterial, …)`
    // does NOT require `Damped`, so a material with no `loss_factor` reaches this
    // trampoline and the compiler cannot catch it. Declaring `MaterialDamping`
    // over such a material is an author error with no honest answer: the
    // modal-strain-energy ratio it selects is undefined without η, and reporting
    // ζ = 0 would be indistinguishable from a genuinely undamped model.
    //
    // SINGLE DECISION POINT. [`plan_modal_damping`] owns BOTH the plan and that
    // rejection — its `Err` arm IS the missing-η case — so no second site can
    // reconstruct ζ = 0 from an absent loss factor. An earlier shape split the
    // two (a `classify_damping` + `extract_loss_factor` guard here, and an
    // `unwrap_or(0.0)` floor inside the planner) and was only correct so long as
    // the two stayed ordered; folding them removes that cross-site invariant
    // along with a duplicate classification per solve.
    //
    // ORDERING. Placed AFTER the density guard (1) so a material missing BOTH a
    // density and a loss factor still reports `E_ModalNoMassMatrix` first — that
    // is the more fundamental failure (without M there is no eigenproblem at all,
    // damped or not), matching how the transient path orders its guards by
    // root-cause depth. Placed BEFORE the mesh build, the cache lookup and the
    // assembly because the rejection is a genuine SHORT-CIRCUIT: no eigensolve is
    // run for a solve whose declared damping intent cannot be honoured. Mirrors
    // `no_mass_matrix_outcome`'s placement. The call is pure and O(1) — it reads
    // only `value_inputs[0]` and `value_inputs[4]` — so it costs nothing here.
    //
    // Nothing downstream changes for a pre-#6878 descriptor: the eigensolve, the
    // assembly cache key (which deliberately EXCLUDES damping) and the
    // `ModalResult.damping` echo are all untouched.
    let (plan, damping_diagnostics) = match plan_modal_damping(&value_inputs[4], &value_inputs[0]) {
        Ok(planned) => planned,
        Err(outcome) => {
            return ModalTrampolineRun {
                outcome,
                reused_assembly: false,
            };
        }
    };

    // ── (2) material elastic constants (E, ν), decoded as an ElasticMaterial ─
    // After the density guard and the damping plan, so their ordering holds.
    let material = match IsotropicElastic::decode(&value_inputs[0]) {
        Ok(material) => material,
        Err(err) => return ModalTrampolineRun::decode_failed(err),
    };

    // ── (3) geometry scalars (SI metres) ─────────────────────────────────────
    let dims = (|| {
        Ok::<_, InputDecodeError>((
            read_positional(&value_inputs[1], "length", &length_spec())?,
            read_positional(&value_inputs[2], "width", &length_spec())?,
            read_positional(&value_inputs[3], "height", &length_spec())?,
        ))
    })();
    let (length, width, height) = match dims {
        Ok(dims) => dims,
        Err(err) => return ModalTrampolineRun::decode_failed(err),
    };
    // Build the beam mesh once and share it between the BC realization (4) and
    // the eigensolve (5); both index DOFs against the same node numbering.
    let mesh = build_beam_mesh(length, width, height);

    // ── (4) ModalOptions: eigen knobs, excitation direction, damping, BCs ────
    let options = &value_inputs[4];
    let (n_modes, tol, max_iters, sigma) = extract_eigen_knobs(options);
    let reference_direction = match extract_reference_direction(options) {
        Ok(direction) => direction,
        Err(err) => return ModalTrampolineRun::decode_failed(err),
    };
    // Task #6878: `plan` / `damping_diagnostics` are already resolved at (1b)
    // above — genuinely above the mesh build, not merely above the assembly —
    // because the planner's rejection arm must short-circuit before any of it.
    let element_order = extract_element_order(options);
    // Map the order to the cache-key discriminant from the SAME source that picks
    // the ModalMesh below, so the key and the assembled (K, M) can never disagree
    // (task 4066: P1 and P2 assemble distinct matrices and node counts).
    let element_order_disc: u8 = match element_order {
        ElementOrder::P1 => 0,
        ElementOrder::P2 => 1,
    };
    // P2 promotes the beam mesh to 10-node tets ONCE here; the promoted node set
    // then drives BOTH the Dirichlet BC realization AND the K/M assembly in
    // `solve_modal_core` (handed across as `ModalMesh::P2`). P2 promotion inserts
    // edge-midpoint nodes, so the face-coordinate BC selection must run over the
    // PROMOTED nodes — otherwise a clamped/pinned face would miss its midpoint
    // nodes and be only partially constrained. Promoting once (instead of once for
    // BCs and again inside the core solve) removes the duplicated O(elements) walk
    // and the risk of the two promotions drifting. P1 borrows the original mesh.
    let promoted_p2 = match element_order {
        ElementOrder::P1 => None,
        ElementOrder::P2 => Some(promote_beam_mesh_to_p2(&mesh)),
    };
    let modal_mesh = match &promoted_p2 {
        None => ModalMesh::P1(&mesh),
        Some((nodes, tets)) => ModalMesh::P2 { nodes, tets },
    };
    // BC selection reads only node coordinates, so it takes the order-correct node
    // slice directly (no half-populated `BeamMesh` sentinel): the P1 mesh nodes or
    // the promoted P2 node set, whichever `modal_mesh` carries.
    let DirichletRealization { bcs, diagnostics: bc_diagnostics } =
        build_dirichlet_bcs(options, modal_mesh.nodes(), length, width, height);
    let eigen_opts = EigenSolverOptions {
        n_modes,
        tol,
        max_iters,
        sigma,
    };

    // ── (5) cache lookup: reuse the assembled (K, M) on a key HIT ────────────
    // The key captures EXACTLY the (K, M)-determining inputs (geometry + material
    // + element_order); n_modes / tol / shift_frequency / max_iters /
    // boundary_conditions / damping / reference_direction are excluded, so a
    // call differing only in those HITs. On a miss (or no prior) assemble fresh.
    // The cheap mesh + BCs above are rebuilt either way — a HIT still needs them
    // to realize the Dirichlet BCs by coordinate; only the expensive (K, M)
    // assembly is reused.
    let key = ModalCacheKey::new(
        length,
        width,
        height,
        material.youngs_modulus,
        material.poisson_ratio,
        density,
        element_order_disc,
    );
    // Borrow the prior cache first, then clone the assembled (K, M) ONLY on a
    // confirmed key HIT. A deep clone copies both faer matrices (Vec-backed full
    // copies); doing it unconditionally — before the `matches` check — would waste
    // that work on a MISS (geometry/material/element_order changed), where the
    // clone is immediately discarded and we re-assemble anyway.
    let prior_cache = prior_warm_state.and_then(|s| s.downcast_ref::<ModalAnalysisCache>());
    let (assembly, reused_assembly) = match prior_cache {
        Some(cache) if cache.key.matches(&key) => (cache.assembly.clone(), true),
        _ => (assemble_modal_km(modal_mesh, density, &material), false),
    };

    // Cancellation checkpoint: after assembly/recovery, before the costly
    // eigensolve. A cancel observed here drops the (possibly freshly-assembled)
    // matrices without donating them; run_compute_dispatch restores the prior
    // warm state on a Cancelled outcome (so reused_assembly is reported false).
    if cancellation.is_cancelled() {
        return ModalTrampolineRun {
            outcome: ComputeOutcome::Cancelled,
            reused_assembly: false,
        };
    }

    // Free-DOF eigensolve over the reused-or-fresh assembly (the cheap half).
    let core = eigensolve_modal(&assembly, reference_direction, &bcs, &eigen_opts);

    // ── (6) modes list: one Mode StructureInstance per returned mode ─────────
    // phi_full and frequencies are pushed in lockstep by solve_modal_core; assert
    // the invariant in debug builds so a future upstream change trips loudly.
    debug_assert_eq!(
        core.phi_full.len(),
        core.frequencies.len(),
        "phi_full and frequencies must have equal length (got {} vs {})",
        core.phi_full.len(),
        core.frequencies.len()
    );
    let modes_list: Vec<Value> = core
        .frequencies
        .iter()
        .enumerate()
        .map(|(i, &f)| {
            let omega = 2.0 * PI * f;
            // Task #6878: ADDITIVE composition, ζ_i = ζ_material + ζ_extra(ω_i).
            // The sum and its near-zero-ω floor both belong to
            // `total_damping_ratio`, whose doc argues them; the sum is NOT
            // written out here precisely because that would put the material
            // half outside the floor.
            //
            // B4 (no regression) holds BY CONSTRUCTION, not by inspection: for
            // `Absent` / `NoDamping` / `Rayleigh` / `Unsupported`,
            // `zeta_material` is exactly 0.0 and `(alpha, beta)` are bit-for-bit
            // what the pre-#6878 Rayleigh-only read returned, and
            // `total_damping_ratio(0.0, α, β, ω)` IS `rayleigh_damping_ratio(α,
            // β, ω)` — the latter is defined as the former in
            // `free_vibration.rs`. Those results are therefore byte-identical.
            //
            // Getting the floor wrong here would not be cosmetic:
            // `run_transient_response` reads `Mode.damping_ratio` back into the
            // modal integrator AND into its cache key.
            let damping_ratio =
                total_damping_ratio(plan.zeta_material, plan.alpha, plan.beta, omega);
            let participation_mass = core.participation_mass.get(i).copied().unwrap_or(0.0);
            let fields: PersistentMap<String, Value> = [
                // `Mode.frequency : Frequency` (modal_analysis.ri, task 4548) —
                // emit a dimensioned Scalar, not a bare Real placeholder.
                (
                    "frequency".to_string(),
                    Value::Scalar {
                        si_value: f,
                        dimension: DimensionVector::FREQUENCY,
                    },
                ),
                (
                    "shape".to_string(),
                    core.phi_full
                        .get(i)
                        .map(|p| mode_shape_value(p))
                        .unwrap_or(Value::Undef),
                ),
                (
                    "participation_mass".to_string(),
                    Value::Real(participation_mass),
                ),
                ("damping_ratio".to_string(), Value::Real(damping_ratio)),
            ]
            .into_iter()
            .collect();
            Value::StructureInstance(Box::new(StructureInstanceData {
                type_id: StructureTypeId(u32::MAX),
                type_name: "Mode".to_string(),
                version: 1,
                fields,
            }))
        })
        .collect();

    // ── (7) ModalResult: echo the input BCs + damping, report matrix norms ───
    let boundary_conditions = field_or(options, "boundary_conditions", Value::List(Vec::new()));
    let damping = field_or(options, "damping", Value::Undef);
    // topology: Value::Undef on the synthetic-beam path (no B-rep attributed
    // mesh available); always present as a stable field contract for R3b.
    // When an attributed realized VolumeMesh with per-face normals is
    // available, build_modal_topology_value returns a populated CarriedTopology
    // encoding; today the modal path never reaches that branch (task 4654 R3a
    // scope boundary — real wiring deferred to R3b/follow-up).
    let topology_val = build_modal_topology_value();
    let result_fields: PersistentMap<String, Value> = [
        ("part".to_string(), placeholder_part()),
        ("modes".to_string(), Value::List(modes_list)),
        ("boundary_conditions".to_string(), boundary_conditions),
        ("damping".to_string(), damping),
        (
            "mass_matrix_norm".to_string(),
            Value::Real(core.mass_matrix_norm),
        ),
        (
            "stiffness_matrix_norm".to_string(),
            Value::Real(core.stiffness_matrix_norm),
        ),
        ("topology".to_string(), topology_val),
    ]
    .into_iter()
    .collect();
    let result = Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "ModalResult".to_string(),
        version: 1,
        fields: result_fields,
    }));

    // ── (8) donate the assembled (K, M) as warm state (task κ) ───────────────
    // `run_compute_dispatch` donates `new_warm_state` to the Compute node on a
    // Completed outcome (and restores the prior on Cancelled/Failed). `key` is a
    // `Copy` ModalCacheKey, so reusing it from the (5) match guard is fine.
    // `cost_per_byte` is the reciprocal of the cache's estimated byte size — a
    // bigger cached (K, M) is pricier to retain in the warm-state pool (mirrors
    // elastic_static.rs). `into_opaque_state` walks the CSR payload once and hands
    // back that `size_bytes`, so `cost_per_byte` reuses the single measurement
    // rather than recomputing it. `size_bytes` always includes the flat key (> 0),
    // so the `None` branch is unreachable for a real assembly but kept for parity.
    let cache = ModalAnalysisCache { key, assembly };
    let (state, size_bytes) = cache.into_opaque_state();
    let cost_per_byte = if size_bytes > 0 {
        Some(1.0 / size_bytes as f64)
    } else {
        None
    };
    let new_warm_state = Some(state);
    // BC-realization notes FIRST, then the damping plan's, then the solve's own:
    // an author reading a `W_ModalRigidBodyMode` warning wants the realization
    // that produced it above the warning, not below. The damping notes sit
    // between them because they describe the same INPUT-interpretation stage as
    // the BC realization (what the trampoline made of the options you wrote),
    // whereas `core.diagnostics` reports what the SOLVE then found. Ordering is
    // deterministic by construction — all three are plain appends, none depends
    // on iteration order.
    let mut diagnostics = bc_diagnostics;
    diagnostics.extend(damping_diagnostics);
    diagnostics.extend(core.diagnostics);
    let outcome = ComputeOutcome::Completed {
        result,
        new_warm_state,
        cost_per_byte,
        diagnostics,
        structured_detail: vec![],
    };
    ModalTrampolineRun {
        outcome,
        reused_assembly,
    }
}

/// `@optimized("modal::free_vibration")` public `ComputeFn` for `fn
/// modal_analysis` (task ζ; registered in `compute_targets::mod`). A thin
/// wrapper over the in-crate core [`run_modal_analysis`]: it forwards the prior
/// warm state and the cancellation handle and surfaces only the
/// [`ComputeOutcome`]. Warm-state donation/recovery (the assembled `(K, M)`
/// cache) and cooperative cancellation live in the core (task κ); the core's
/// white-box `reused_assembly` flag is for in-crate amortization tests only.
pub fn solve_modal_analysis_trampoline(
    value_inputs: &[Value],
    _realization_inputs: &[RealizationReadHandle],
    _options: &Value,
    prior_warm_state: Option<&OpaqueState>,
    cancellation: &CancellationHandle,
) -> ComputeOutcome {
    run_modal_analysis(value_inputs, prior_warm_state, cancellation).outcome
}

// ---------------------------------------------------------------------------
// Mechanism-modal bridge (modal::mechanism_modal) — task 4271
// ---------------------------------------------------------------------------
//
// Lumped generalized-coordinate eigensolve: one generalized DOF per spanning-tree
// body.  Diagonal M[i,i] = body_i scalar mass; diagonal K[i,i] = body_i's inbound
// joint spring_rate (0 for rigid joints).  K is assembled via `add_joint_stiffness`
// over a zero base (the same primitive the kernel test joint_stiffness_modal_frequency.rs
// uses).  First-mode λ₀ = k/m (closed-form exact for a diagonal system), returned as
// f = √λ₀/(2π) Hz via `eigenvalue_to_frequency_hz`.
//
// When the assembled DOF count n_dof < 2, `solve_eigen_dense` (faer dense QZ) requires
// n ≥ 2 for its scratch-buffer allocation.  We pad one stiff anchor DOF:
//   λ_anchor = max(physical_λ_max, 1.0) · 1e8
//   K[n_dof, n_dof] = λ_anchor   M[n_dof, n_dof] = 1.0
// The anchor is always the highest mode; physical modes = eigenvalues[0..n_dof].
// Mirrors the anchor trick in joint_stiffness_modal_frequency.rs §10.1.

/// Reason why a `spring_rate` scalar was skipped (not added to the stiffness
/// matrix) by [`spring_rate_for_lumped_dof`].
///
/// The caller is responsible for formatting the body-index-specific warning
/// message so that users can locate the offending joint.
#[derive(Debug, Clone, Copy)]
enum StiffnessSkipKind {
    /// `ROTATIONAL_STIFFNESS` (N·m/rad²) — `k_θ / m` is dimensionally wrong;
    /// the correct eigenvalue is `k_θ / I_body` (moment of inertia).
    Rotational,
    /// A finite scalar dimension that is neither `TRANSLATIONAL_STIFFNESS`
    /// (N/m) nor `DIMENSIONLESS` — e.g. FORCE, LENGTH, or any other unit that
    /// would make `λ = k / m_body` physically meaningless.  Silently accepting
    /// it would propagate an upstream dimension-labelling bug undetected.
    UnexpectedDimension,
}

/// Extract a finite SI f64 from a `Value::Scalar` or `Value::Option(Some(Scalar))`,
/// with a strict dimension guard for the lumped generalized-coordinate DOF model.
///
/// Returns `(Some(k), None)` when the value is a finite scalar whose dimension is
/// `TRANSLATIONAL_STIFFNESS` (N/m) or `DIMENSIONLESS` — the only two dimensions
/// accepted by the lumped model where `λ = k / m_body`.
///
/// Returns `(None, Some(StiffnessSkipKind::Rotational))` when the dimension is
/// `ROTATIONAL_STIFFNESS` (N·m/rad²) — the caller should emit a warning because
/// `k_θ / m` is dimensionally wrong; the correct eigenvalue is `k_θ / I_body`.
///
/// Returns `(None, Some(StiffnessSkipKind::UnexpectedDimension))` for any other
/// finite scalar dimension (FORCE, LENGTH, PRESSURE, etc.) — the caller should
/// emit a warning and skip, rather than silently accepting a wrong-dimension value
/// that would produce a plausible-but-wrong frequency.
///
/// Returns `(None, None)` for non-scalar, non-finite, or structurally absent values.
///
/// Replicates the `scalar_si` unwrapping convention from `reify_stdlib::flexures::common`
/// (which is `pub(super)` and not accessible here).
fn spring_rate_for_lumped_dof(v: &Value) -> (Option<f64>, Option<StiffnessSkipKind>) {
    match v {
        Value::Scalar { si_value, dimension } if si_value.is_finite() => {
            if *dimension == DimensionVector::ROTATIONAL_STIFFNESS {
                (None, Some(StiffnessSkipKind::Rotational))
            } else if *dimension == DimensionVector::TRANSLATIONAL_STIFFNESS
                || *dimension == DimensionVector::DIMENSIONLESS
            {
                (Some(*si_value), None) // accepted dimensions
            } else {
                (None, Some(StiffnessSkipKind::UnexpectedDimension))
            }
        }
        Value::Option(Some(inner)) => spring_rate_for_lumped_dof(inner),
        _ => (None, None),
    }
}

/// Assemble the diagonal stiffness K and mass M for a lumped
/// generalized-coordinate mechanism model.
///
/// Returns `(Some((K, M, n_dof)), diagnostics)` where:
/// - `K` is an `n_dof × n_dof` diagonal `SparseRowMat` with `K[i,i] =` the
///   spring_rate of body `i`'s inbound `at` joint (0 for rigid joints or for
///   springs skipped with a warning).
/// - `M` is an `n_dof × n_dof` diagonal `SparseRowMat` with `M[i,i] =` body
///   `i`'s scalar mass extracted via the canonical two-step
///   `resolve_body_mass` → `MassProperties::from_value`.
/// - `n_dof` = number of spanning-tree bodies (= `bodies.len()` for open chains).
/// - `diagnostics` is a `Vec<Diagnostic>` of non-fatal advisory messages (e.g. a
///   `W_MechanismModalRotationalDOF` when a joint has `ROTATIONAL_STIFFNESS` —
///   those springs are treated as rigid because `k_θ / m` is dimensionally wrong).
///
/// Returns `(None, diagnostics)` when assembly fails.  `diagnostics` will
/// contain an `Error`-severity `E_MechanismModalNoMass` entry with the
/// offending body's list-index and `id` field when the failure is a
/// per-body mass problem (unresolvable or non-positive mass).  The vec is
/// empty for structural failures (non-Map `mechanism`, missing "bodies"
/// field, `n_dof == 0`, or the closed-chain defence-in-depth backstop).
///
/// Mirrors `assemble_modal_km` for the FEA-beam path (step (3) of run_modal_analysis)
/// but uses the lumped DOF model instead of the 3·n_nodes FEA model.
type MechanismKm = (SparseRowMat<usize, f64>, SparseRowMat<usize, f64>, usize);
fn assemble_mechanism_km(
    mechanism: &Value,
) -> (Option<MechanismKm>, Vec<Diagnostic>) {
    let mech_map = match mechanism {
        Value::Map(m) => m,
        _ => return (None, Vec::new()),
    };
    let bodies = match mech_map.get(&Value::String("bodies".to_string())) {
        Some(Value::List(b)) => b,
        _ => return (None, Vec::new()),
    };
    let n_loop = match mech_map.get(&Value::String("loop_closures".to_string())) {
        Some(Value::List(l)) => l.len(),
        _ => 0,
    };
    // Defence-in-depth backstop: run_mechanism_modal pre-checks loop_closures
    // and returns a distinct E_MechanismModalClosedChain diagnostic. If somehow
    // called with a closed-chain mechanism, return (None, empty) to avoid
    // assembling a wrong K/M (the lumped model assumes one DOF per tree body;
    // closed chains break that invariant).
    if n_loop > 0 {
        return (None, Vec::new());
    }
    let n_dof = bodies.len();
    if n_dof == 0 {
        return (None, Vec::new());
    }
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut mass_trips: Vec<Triplet<usize, usize, f64>> = Vec::new();
    let mut contributions: Vec<JointStiffness> = Vec::new();
    for (i, body) in bodies.iter().enumerate() {
        // Extract body "id" field for richer diagnostics.
        let body_id_tag: String = if let Value::Map(bm) = body {
            match bm.get(&Value::String("id".to_string())) {
                Some(Value::Int(id)) => format!(" (id={id})"),
                _ => String::new(),
            }
        } else {
            String::new()
        };

        // Canonical two-step mass read-path (task constraint).
        let mp = match resolve_body_mass(body) {
            Some(mp) => mp,
            None => {
                diagnostics.push(Diagnostic::error(format!(
                    "E_MechanismModalNoMass: body at list index {i}{body_id_tag} has \
                     an unresolvable mass (no MassProperties solid). The lumped \
                     generalized-coordinate eigenproblem Kφ = λMφ requires a known \
                     scalar mass for every spanning-tree body — returning an empty \
                     modal result.",
                )));
                return (None, diagnostics);
            }
        };
        let MassProperties { mass, .. } = match MassProperties::from_value(&mp) {
            Some(v) => v,
            None => {
                diagnostics.push(Diagnostic::error(format!(
                    "E_MechanismModalNoMass: body at list index {i}{body_id_tag} has \
                     a MassProperties solid but MassProperties::from_value could not \
                     extract its scalar mass. The lumped generalized-coordinate \
                     eigenproblem Kφ = λMφ is undefined — returning an empty \
                     modal result.",
                )));
                return (None, diagnostics);
            }
        };
        // Guard: a zero or negative diagonal mass makes Kφ=λMφ singular.
        // Route to the degenerate result rather than letting inf/NaN propagate
        // from solve_eigen_dense into the returned frequencies.
        if mass <= 0.0 {
            diagnostics.push(Diagnostic::error(format!(
                "E_MechanismModalNoMass: body at list index {i}{body_id_tag} has \
                 non-positive mass ({mass} kg). The lumped generalized-coordinate \
                 model requires mass > 0 to form a positive-definite M matrix — \
                 returning an empty modal result.",
            )));
            return (None, diagnostics);
        }
        mass_trips.push(Triplet::new(i, i, mass));
        // Spring_rate from the inbound `at` joint (flexure) or absent (rigid).
        // spring_rate_for_lumped_dof checks the dimension: only
        // TRANSLATIONAL_STIFFNESS (N/m) and DIMENSIONLESS are accepted.
        // Rotational and other wrong-dim springs emit a warning and are treated
        // as rigid (zero stiffness contribution), because k_θ/m or k_wrong/m
        // would give a dimensionally meaningless frequency.
        if let Value::Map(bm) = body
            && let Some(Value::Map(jm)) = bm.get(&Value::String("at".to_string()))
            && let Some(sr) = jm.get(&Value::String("spring_rate".to_string()))
        {
            let (k_opt, skip_kind) = spring_rate_for_lumped_dof(sr);
            match skip_kind {
                Some(StiffnessSkipKind::Rotational) => {
                    diagnostics.push(Diagnostic::warning(format!(
                        "W_MechanismModalRotationalDOF: body {i}{body_id_tag} has a \
                         spring_rate with RotationalStiffness dimension (N·m/rad²). The \
                         lumped generalized-coordinate model computes λ = k / m_body \
                         (translational DOF). A revolute/notch flexure requires \
                         λ = k_θ / I_body — using k_θ / m gives a dimensionally wrong \
                         frequency. This spring is treated as rigid (zero stiffness \
                         contribution for body {i}).",
                    )));
                }
                Some(StiffnessSkipKind::UnexpectedDimension) => {
                    diagnostics.push(Diagnostic::warning(format!(
                        "W_MechanismModalUnexpectedSpringDim: body {i}{body_id_tag} has \
                         a spring_rate with an unexpected dimension (expected \
                         TRANSLATIONAL_STIFFNESS [N/m] or DIMENSIONLESS). The lumped \
                         generalized-coordinate model computes λ = k / m_body and \
                         requires a translational spring_rate in N/m; any other \
                         dimension would produce a physically wrong frequency. This \
                         spring is treated as rigid (zero stiffness contribution for \
                         body {i}).",
                    )));
                }
                None => {
                    if let Some(k) = k_opt {
                        contributions.push(JointStiffness { dof: i, stiffness: k });
                    }
                }
            }
        }
    }
    let m_mat = SparseRowMat::try_new_from_triplets(n_dof, n_dof, &mass_trips)
        .expect("mechanism mass-matrix triplet build must succeed");
    // Zero base K: add_joint_stiffness over an empty (0-entry) sparse matrix.
    let k_zero = SparseRowMat::try_new_from_triplets(n_dof, n_dof, &[])
        .expect("zero stiffness-matrix build must succeed");
    let k_mat = add_joint_stiffness(&k_zero, &contributions);
    (Some((k_mat, m_mat, n_dof)), diagnostics)
}

/// Extract the value stored at diagonal position `i` from a sparse CSR matrix.
/// Returns `0.0` when the entry is structurally absent (rigid joints, etc.).
/// Used by [`run_mechanism_modal`] for the anchor-pad λ_max estimate.
fn get_sparse_diag(mat: &SparseRowMat<usize, f64>, i: usize) -> f64 {
    let sym = mat.symbolic();
    let cols = sym.col_idx_of_row_raw(i);
    let vals = mat.val_of_row(i);
    for (col_raw, &val) in cols.iter().zip(vals.iter()) {
        if *col_raw == i {
            return val;
        }
    }
    0.0
}

/// Build one lumped-model `Mode`. Field dispositions (INV-PD-2):
///
/// - `frequency`, `damping_ratio`: populated from the solve.
/// - `shape`: degraded to `Undef`. The lumped eigenvector is one scalar
///   generalized coordinate per spanning-tree body, so there is no per-node
///   `Vector3` displacement field to report.
/// - `participation_mass`: degraded to `Undef`. It is a projection onto
///   `ModalOptions.reference_direction`, but the lumped DOFs carry no spatial
///   direction that the solve uses.
fn mechanism_mode_value(frequency_hz: f64, damping_ratio: f64) -> Value {
    let fields: PersistentMap<String, Value> = [
        (
            "frequency".to_string(),
            Value::Scalar {
                si_value: frequency_hz,
                dimension: DimensionVector::FREQUENCY,
            },
        ),
        ("shape".to_string(), Value::Undef),
        ("participation_mass".to_string(), Value::Undef),
        ("damping_ratio".to_string(), Value::Real(damping_ratio)),
    ]
    .into_iter()
    .collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "Mode".to_string(),
        version: 1,
        fields,
    }))
}

/// Build the lumped-model `ModalResult`. Field dispositions (INV-PD-2):
///
/// - `part`: allowlisted to #7097, which owns replacing [`placeholder_part`].
/// - `modes`: populated, one [`mechanism_mode_value`] per physical mode.
/// - `boundary_conditions`: degraded to `Undef`. The joint tree, not a
///   `Support`, constrains the lumped solve, so `[]` or an echo of the
///   caller's list would misreport it.
/// - `damping`: populated input-conditionally, as the echo of the caller's
///   `ModalOptions.damping` descriptor (task #6875); `Undef` when the caller
///   supplied none.
/// - `mass_matrix_norm` / `stiffness_matrix_norm`: populated with the
///   Frobenius norms of the physical lumped M and K, excluding the anchor DOF.
/// - `topology`: an undeclared write owned by #7097; always `Undef` here
///   ([`build_modal_topology_value`]).
fn mechanism_modal_result_value(
    modes: Vec<Value>,
    damping: Value,
    mass_matrix_norm: f64,
    stiffness_matrix_norm: f64,
) -> Value {
    let fields: PersistentMap<String, Value> = [
        ("part".to_string(), placeholder_part()),
        ("modes".to_string(), Value::List(modes)),
        ("boundary_conditions".to_string(), Value::Undef),
        ("damping".to_string(), damping),
        (
            "mass_matrix_norm".to_string(),
            Value::Real(mass_matrix_norm),
        ),
        (
            "stiffness_matrix_norm".to_string(),
            Value::Real(stiffness_matrix_norm),
        ),
        ("topology".to_string(), build_modal_topology_value()),
    ]
    .into_iter()
    .collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "ModalResult".to_string(),
        version: 1,
        fields,
    }))
}

/// The lumped path's `W_ModalOptionUnsupported` Warning for a non-zero
/// `ModalOptions.shift_frequency` (Hz) — `None` at the `0Hz` default. The
/// lumped model always returns its lowest modes, so a requested shift would
/// otherwise be dropped silently.
fn mechanism_shift_unsupported_diagnostic(shift_hz: f64) -> Option<Diagnostic> {
    (shift_hz != 0.0).then(|| {
        Diagnostic::warning(format!(
            "W_ModalOptionUnsupported: ModalOptions.shift_frequency = {shift_hz} Hz is \
             declared but not yet honored by the mechanism_modal_analysis (lumped) \
             trampoline (the lumped model always returns its lowest modes; #7263); \
             solve falls back to the default 0 Hz",
        ))
        .with_code(DiagnosticCode::ModalOptionUnsupported)
    })
}

/// The stdlib fn [`run_mechanism_modal`] implements, named in its decode
/// diagnostics.
const MECHANISM_MODAL_ANALYSIS: &str = "mechanism_modal_analysis";

/// Core implementation for the `modal::mechanism_modal` compute target (task
/// #4271).
///
/// Builds a lumped generalized-coordinate eigenproblem from the assembled
/// `(K, M)` (via [`assemble_mechanism_km`]), solves it with
/// [`solve_eigen_dense`], and shapes the result as a `ModalResult`
/// `Value::StructureInstance`.
///
/// **Per-mode damping (task #6875)**: each `Mode` carries the Rayleigh ratio
/// ζ_i = (α + β·ω_i²)/(2·ω_i) computed from the `ModalOptions.damping`
/// descriptor the caller supplied, via the same [`classify_damping`] seam the
/// FEA path ([`run_modal_analysis`]) discriminates on. This path then applies
/// [`rayleigh_damping_ratio`] directly rather than the composing
/// `total_damping_ratio`: the modal-strain-energy term is undefined for a lumped
/// model (see the `DampingKind::Material` arm below).
/// `NoDamping`, an absent `damping` field, and a rigid-joint ω = 0 mode all
/// give ζ_i = 0.
///
/// **Field dispositions (INV-PD-2)**, with their reasons, are recorded at
/// [`mechanism_mode_value`] and [`mechanism_modal_result_value`]: `Mode.shape`
/// and `Mode.participation_mass` are `Undef`, and the matrix norms are those
/// of the physical lumped M and K.
///
/// DOF model: one generalized DOF per spanning-tree body.  Diagonal M[i,i] =
/// body scalar mass; diagonal K[i,i] = body inbound joint spring_rate (0 for
/// rigid joints).  First-mode λ₀ = k/m (closed-form exact for diagonal
/// system) → f = √λ₀/(2π) Hz via [`eigenvalue_to_frequency_hz`].
///
/// Returns a degenerate empty-modes `ModalResult` with an `Error` diagnostic
/// when the mechanism has no spanning-tree bodies or a body mass is
/// unresolvable.
///
/// **`ModalOptions.n_modes` is respected**: the returned modes list is
/// truncated to `n_modes` when `n_modes < n_physical_modes`.
/// `ModalOptions.shift_frequency` is read and WARNED, not honored: a non-zero
/// value carries [`mechanism_shift_unsupported_diagnostic`]'s Warning and the
/// solve still returns the lowest modes (honoring it is #7263's).
/// `ModalOptions.boundary_conditions` and `reference_direction` are unused
/// (they are FEA-mesh concepts without meaning in the lumped model), so
/// `ModalResult.boundary_conditions` is `Undef` rather than an echo. Any
/// input-side warning for the two belongs to INV-PD-1
/// (`docs/prds/v0_6/trampoline-param-drop-closure.md`).
///
/// **Multi-body advisory**: for `n_dof ≥ 2` the model uses a strictly diagonal
/// M and K (one uncoupled DOF per body), which ignores inertial cross-coupling.
/// An advisory diagnostic is emitted so callers do not mistake the per-body
/// uncoupled frequencies for true coupled multi-body modes.
///
/// Closed-chain mechanisms (any non-empty `loop_closures` list) are not
/// supported and return the degenerate result. Only open-chain mechanisms are
/// handled.
fn run_mechanism_modal(
    value_inputs: &[Value],
    _prior_warm_state: Option<&OpaqueState>,
    cancellation: &CancellationHandle,
) -> ComputeOutcome {
    // ── (0) cancellation checkpoint on entry ──────────────────────────────────
    if cancellation.is_cancelled() {
        return ComputeOutcome::Cancelled;
    }

    // ── (1a) closed-chain guard (distinct diagnostic from the no-mass case) ─────
    // Closed-chain mechanisms (non-empty loop_closures) are not supported: the
    // lumped model assigns one generalized DOF per tree body, which requires an
    // open spanning tree. Distinguish this from "no mass" so users get a
    // actionable message rather than a confusing "mass unresolvable" error.
    let mechanism = value_inputs.first().unwrap_or(&Value::Undef);
    if let Value::Map(mech_map) = mechanism {
        let has_closures = matches!(
            mech_map.get(&Value::String("loop_closures".to_string())),
            Some(Value::List(lc)) if !lc.is_empty()
        );
        if has_closures {
            let diag = Diagnostic::error(
                "E_MechanismModalClosedChain: closed-chain mechanisms (non-empty \
                 loop_closures) are not supported by the lumped generalized-coordinate \
                 modal model. Only open-chain mechanisms (spanning-tree topologies) are \
                 handled — returning an empty modal result.",
            );
            return ComputeOutcome::Completed {
                result: degenerate_modal_result(),
                new_warm_state: None,
                cost_per_byte: None,
                diagnostics: vec![diag],
                structured_detail: vec![],
            };
        }
    }

    // ── (1b) M/K assembly — includes per-body-index error messages on failure ─
    let (km_opt, mut diagnostics) = assemble_mechanism_km(mechanism);
    let (k_mat, m_mat, n_dof) = match km_opt {
        Some((k, m, n)) => (k, m, n),
        None => {
            // If assemble_mechanism_km already pushed a body-specific Error
            // diagnostic, use it. Otherwise emit the generic structural error
            // (non-Map mechanism, no "bodies" field, or n_dof == 0).
            if !diagnostics.iter().any(|d| d.severity == reify_core::Severity::Error) {
                diagnostics.push(Diagnostic::error(
                    "E_MechanismModalNoMass: the mechanism has no spanning-tree bodies \
                     or a body's mass is unresolvable or non-positive; the lumped \
                     generalized-coordinate eigenproblem Kφ = λMφ is undefined — \
                     returning an empty modal result.",
                ));
            }
            return ComputeOutcome::Completed {
                result: degenerate_modal_result(),
                new_warm_state: None,
                cost_per_byte: None,
                diagnostics,
                structured_detail: vec![],
            };
        }
    };
    // Norms of the PHYSICAL lumped M and K, taken before the step-(2) anchor
    // pad for the same reason the anchor's mode is kept out of `modes`.
    let mass_matrix_norm = frobenius_norm(&m_mat);
    let stiffness_matrix_norm = frobenius_norm(&k_mat);

    // ── (1c) multi-body uncoupled-estimate advisory (suggestion: S1) ─────────
    // The lumped model uses a strictly diagonal M and K (one DOF per body),
    // which ignores inertial cross-coupling between bodies in a serial chain.
    // For n_dof ≥ 2 the returned frequencies are per-body uncoupled estimates
    // (√(kᵢ/mᵢ)/(2π)), not the true coupled multi-body modes.  Surface this
    // so callers don't mistake the result for a fully-coupled modal solve.
    if n_dof >= 2 {
        diagnostics.push(Diagnostic::warning(format!(
            "W_MechanismModalUncoupledEstimate: the lumped generalized-coordinate \
             model uses a strictly diagonal M and K (n_dof={n_dof} decoupled bodies). \
             Returned frequencies are per-body uncoupled estimates √(kᵢ/mᵢ)/(2π), \
             NOT the true coupled multi-body modes (which require off-diagonal inertial \
             coupling terms). For a single-DOF mechanism this estimate is exact; \
             for multi-DOF serial chains it is an approximation.",
        )));
    }

    // ── (2) anchor-pad when n_dof < 2 (faer dense QZ requires n ≥ 2) ─────────
    // Mirrors joint_stiffness_modal_frequency.rs §10.1: append one stiff
    // anchor DOF so it is always the highest mode and the physical mode stays
    // modes[0] after the ascending eigenvalue sort.
    // λ_anchor = max(physical_λ, 1.0) · 1e8 — scales 1e8 above the physical
    // eigenvalue for ANY user k/m ratio, including zero-spring rigid joints.
    let (k_solve, m_solve, padded_size) = if n_dof < 2 {
        let k0 = get_sparse_diag(&k_mat, 0);
        let m0 = get_sparse_diag(&m_mat, 0);
        let physical_lambda = if m0 > 0.0 { k0 / m0 } else { 0.0 };
        let lambda_anchor = physical_lambda.max(1.0) * 1e8;
        let n_pad = n_dof + 1; // = 2 when n_dof = 1

        // Build padded K and M from the physical diagonal entries + anchor.
        let mut k_trips: Vec<Triplet<usize, usize, f64>> = Vec::new();
        for i in 0..n_dof {
            let v = get_sparse_diag(&k_mat, i);
            if v != 0.0 {
                k_trips.push(Triplet::new(i, i, v));
            }
        }
        k_trips.push(Triplet::new(n_dof, n_dof, lambda_anchor));

        let mut m_trips: Vec<Triplet<usize, usize, f64>> = Vec::new();
        for i in 0..n_dof {
            let v = get_sparse_diag(&m_mat, i);
            if v != 0.0 {
                m_trips.push(Triplet::new(i, i, v));
            }
        }
        m_trips.push(Triplet::new(n_dof, n_dof, 1.0));

        let k_pad = SparseRowMat::try_new_from_triplets(n_pad, n_pad, &k_trips)
            .expect("anchor-padded K build must succeed");
        let m_pad = SparseRowMat::try_new_from_triplets(n_pad, n_pad, &m_trips)
            .expect("anchor-padded M build must succeed");
        (k_pad, m_pad, n_pad)
    } else {
        let sz = n_dof;
        (k_mat, m_mat, sz)
    };

    // ── (3) dense QZ eigensolve ───────────────────────────────────────────────
    // solve_eigen_dense returns eigenvalues ascending by |λ|; physical modes
    // are eigenvalues[0..n_dof].  The lumped model is always small (n_dof =
    // number of bodies), so the dense path is always correct here.
    let eigen_opts = EigenSolverOptions { n_modes: padded_size, ..Default::default() };
    let eigen_result = solve_eigen_dense(&k_solve, &m_solve, eigen_opts);

    // ── (4) convert physical eigenvalues [0..n_dof] to frequencies (Hz) ──────
    let n_physical = n_dof.min(eigen_result.eigenvalues.len());
    // Guard: if the eigensolve under-converged and returned fewer eigenvalues
    // than expected, surface the discrepancy rather than silently returning a
    // truncated list that looks like a healthy solve.
    if n_physical < n_dof {
        diagnostics.push(Diagnostic::warning(format!(
            "W_MechanismModalEigenUnderConverged: the eigensolve returned {n_physical} \
             eigenvalue(s) but {n_dof} physical modes were expected (one per \
             spanning-tree body). The modes list is truncated. If this occurs \
             consistently, consider reporting it as an eigensolver precision issue.",
        )));
    }
    let frequencies: Vec<f64> = eigen_result.eigenvalues[..n_physical]
        .iter()
        .map(|&lambda| eigenvalue_to_frequency_hz(lambda))
        .collect();

    // ── (4b) rigid-body mode advisory ────────────────────────────────────────
    // A body with a rigid inbound joint (no spring_rate) has K[i,i] = 0 in
    // the lumped model, yielding λ = 0 → f = 0 Hz.  This is correct by
    // construction but contradicts the function's stated first-flexural-mode
    // contract: `first_frequency` would return 0 Hz rather than the lowest
    // flexure frequency.  Mirrors the FEA rigid-body-mode diagnostic
    // (eigensolve_modal step 9, W_ModalRigidBodyMode) at the same ω ≤ 1.0
    // rad/s threshold.
    const MECHANISM_RIGID_BODY_OMEGA_TOL: f64 = 1.0; // rad/s
    for (mode_idx, &f) in frequencies.iter().enumerate() {
        let omega = 2.0 * PI * f;
        if is_rigid_body_mode(omega, MECHANISM_RIGID_BODY_OMEGA_TOL) {
            diagnostics.push(Diagnostic::warning(format!(
                "W_MechanismModalRigidBodyMode: mode {mode_idx} has near-zero angular \
                 frequency ω = {omega:.3e} rad/s (≤ {MECHANISM_RIGID_BODY_OMEGA_TOL:.1e}). \
                 Body {mode_idx} has a rigid inbound joint (zero or absent spring_rate) in \
                 the lumped generalized-coordinate model, so its stiffness contribution is \
                 zero. `first_frequency` returns 0 Hz for this mode rather than a flexural \
                 frequency — check that every load-bearing body carries a flexure joint with \
                 a non-zero spring_rate.",
            )));
        }
    }

    // ── (4c) read the caller's ModalOptions ──────────────────────────────────
    // Hoisted above the Mode construction below because step (5) needs the
    // `damping` descriptor per mode; step (5b) reuses the same binding for
    // `n_modes` and step (6) for the descriptor echo.
    //
    // This path CLASSIFIES rather than flattening the descriptor to an (α, β)
    // pair: such a view maps an unimplemented descriptor to (0, 0), which is
    // indistinguishable from a genuinely undamped model.  Reporting the
    // `Unsupported` arm is what
    // keeps the ζ = 0 degrade honest (INV-SF-3, task #6875).  The match is
    // deliberately exhaustive with no `_` catch-all, so adding a fourth
    // `DampingKind` variant fails to compile HERE rather than defaulting to
    // silence.
    //
    // Placement: after assembly succeeded and before the modes are shaped.  A
    // degenerate mechanism (closed chain, unresolvable mass) early-returns above
    // with its own `E_MechanismModal*` Error and has no modes to damp, so the
    // Error is the louder and correct signal there.
    let options = value_inputs.get(1).unwrap_or(&Value::Undef);
    let damping = match classify_damping(options) {
        Ok(damping) => damping,
        Err(err) => return err.into_failed(MECHANISM_MODAL_ANALYSIS),
    };
    let (alpha, beta) = match damping {
        DampingKind::Rayleigh { alpha, beta } => (alpha, beta),
        DampingKind::Unsupported(type_name) => {
            diagnostics.push(Diagnostic::warning(format!(
                "W_MechanismModalUnsupportedDamping: ModalOptions.damping is a \
                 `{type_name}` descriptor, which the lumped generalized-coordinate \
                 mechanism-modal model does not implement. Only `RayleighDamping` \
                 (ζ_i = (α + β·ω_i²)/(2·ω_i)) and `NoDamping` are honored here; every \
                 Mode.damping_ratio is reported as 0 for this solve. ModalResult.damping \
                 still echoes the `{type_name}` descriptor you supplied — the declared \
                 damping intent is NOT applied. Use `RayleighDamping`, or use the FEA \
                 `modal_analysis` path if it supports `{type_name}`.",
            )));
            (0.0, 0.0)
        }
        // Task #6878, the arm this match's deliberate exhaustiveness demanded.
        // `MaterialDamping` keeps the mechanism path's observable behaviour
        // BYTE-IDENTICAL to before #6878: the same coded warning, and ζ = 0 for
        // every mode.
        //
        // Not merely unimplemented here — UNDEFINED here. The lumped
        // generalized-coordinate model has no finite elements, so there is no
        // modal strain energy SE_e to weight η against; the MSE ratio the
        // descriptor selects has no meaning on this path at all. The FEA
        // `modal_analysis` path is where it does, so that is where the message
        // sends the author.
        //
        // The `extra` half is deliberately NOT honored either, even though
        // `rayleigh_damping_ratio` would happily evaluate it: reporting only
        // part of a declared ADDITIVE total, while looking like a successful
        // solve, is a strictly worse silent-failure shape than reporting 0 under
        // a loud warning. Either the whole declared intent is applied or none of
        // it is, and here it cannot be.
        DampingKind::Material { .. } => {
            diagnostics.push(Diagnostic::warning(
                "W_MechanismModalUnsupportedDamping: ModalOptions.damping is a \
                 `MaterialDamping` descriptor, which the lumped \
                 generalized-coordinate mechanism-modal model does not implement. \
                 Only `RayleighDamping` (ζ_i = (α + β·ω_i²)/(2·ω_i)) and \
                 `NoDamping` are honored here; every Mode.damping_ratio is \
                 reported as 0 for this solve. ModalResult.damping still echoes \
                 the `MaterialDamping` descriptor you supplied — the declared \
                 damping intent, INCLUDING its `extra` companion, is NOT applied. \
                 `MaterialDamping` selects the modal-strain-energy value source \
                 ζ_i = ½·(Σ_e η_e·SE_e)/(Σ_e SE_e): a lumped mechanism has no \
                 finite elements and therefore no modal strain energy to weight, \
                 so that ratio is undefined here rather than merely unimplemented. \
                 Use the FEA `modal_analysis` path for material damping, or \
                 `RayleighDamping` on this one."
                    .to_string(),
            ));
            (0.0, 0.0)
        }
        DampingKind::Absent | DampingKind::NoDamping => (0.0, 0.0),
    };

    // ── (5) shape Mode records ───────────────────────────────────────────────
    // `damping_ratio` carries the Rayleigh ratio read from
    // `ModalOptions.damping` (task #6875).
    //
    // ω = 0 needs no extra guard here: `rayleigh_damping_ratio` floors at
    // MIN_OMEGA_FOR_DAMPING = 1e-9 and returns 0.0, so a rigid-joint body
    // (K[i,i] = 0 ⇒ f = 0 Hz, the W_MechanismModalRigidBodyMode case above)
    // yields ζ = 0 rather than a 1/ω blow-up.
    let mut modes_list: Vec<Value> = frequencies
        .iter()
        .map(|&f| mechanism_mode_value(f, rayleigh_damping_ratio(alpha, beta, 2.0 * PI * f)))
        .collect();

    // ── (5b) honour ModalOptions.n_modes — truncate if caller requests fewer ──
    // extract_eigen_knobs falls back to n_modes=10 when options is not a
    // StructureInstance or the field is absent.  Truncate only when the
    // caller explicitly asked for fewer modes than we computed.
    // (`options` is bound at step (4c) above.)
    let (requested_n_modes, _, _, _) = extract_eigen_knobs(options);
    diagnostics.extend(mechanism_shift_unsupported_diagnostic(
        extract_shift_frequency_hz(options),
    ));
    if requested_n_modes < modes_list.len() {
        diagnostics.push(Diagnostic::warning(format!(
            "I_MechanismModalNModesTruncated: ModalOptions.n_modes={requested_n_modes} \
             requested; returning {requested_n_modes} of {n_physical} physical mode(s). \
             Note: the lumped generalized-coordinate model always computes all n_dof \
             physical modes first and then truncates to n_modes.",
        )));
        modes_list.truncate(requested_n_modes);
    }

    // ── (6) shape ModalResult ────────────────────────────────────────────────
    let result = mechanism_modal_result_value(
        modes_list,
        field_or(options, "damping", Value::Undef),
        mass_matrix_norm,
        stiffness_matrix_norm,
    );
    ComputeOutcome::Completed {
        result,
        new_warm_state: None,
        cost_per_byte: None,
        diagnostics,
        structured_detail: vec![],
    }
}

// G-allow: modal::mechanism_modal ComputeFn entry point (task #4271, done) — reached
// only via the fn-pointer registered in compute_targets::register_compute_fns
// (mod.rs), which the orphan audit cannot trace. Wired + tested in this file.
pub fn solve_mechanism_modal_trampoline(
    value_inputs: &[Value],
    _realization_inputs: &[RealizationReadHandle],
    _options: &Value,
    prior_warm_state: Option<&OpaqueState>,
    cancellation: &CancellationHandle,
) -> ComputeOutcome {
    run_mechanism_modal(value_inputs, prior_warm_state, cancellation)
}

// ---------------------------------------------------------------------------
// Trampolines (modal::transient_response, modal::displacement_at) — task ι
// ---------------------------------------------------------------------------

/// Build a degenerate `DisplacementTimeHistory` `Value::StructureInstance`: an
/// empty `t_samples` list and empty `mode_coords`, echoing a degenerate (empty)
/// `ModalResult`. This is the result returned when the transient solve is
/// short-circuited (the step-14 empty-forcing guard) and by the step-10 stub
/// before the full mode-superposition solve lands (step-12). Shaped to the ι
/// structure-def (4 fields, `modal_analysis.ri`); `StructureTypeId(u32::MAX)` is
/// the registry-free sentinel, mirroring [`degenerate_modal_result`].
fn degenerate_displacement_history() -> Value {
    let fields: PersistentMap<String, Value> = [
        ("part".to_string(), placeholder_part()),
        ("modal_result".to_string(), degenerate_modal_result()),
        ("t_samples".to_string(), Value::List(Vec::new())),
        ("mode_coords".to_string(), Value::List(Vec::new())),
    ]
    .into_iter()
    .collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "DisplacementTimeHistory".to_string(),
        version: 1,
        fields,
    }))
}

/// Build the degenerate short-circuit outcome for a `ForcingTimeHistory` that
/// carries no usable sources (`sources` empty or absent): an
/// `E_TransientForcingMissing` `Error` diagnostic plus a degenerate (empty
/// `t_samples` / `mode_coords`) `DisplacementTimeHistory` — no transient was
/// integrated. The transient twin of [`no_mass_matrix_outcome`]; message-based
/// diagnostic (`code: None`) per design_decision #6, and no warm state is
/// donated (ι owns fn+dispatch; caching is λ's job).
///
/// The `ForcingTimeHistory` ctor's `sources.count > 0` constraint
/// (`modal_analysis.ri`) catches the common case at construction, so an e2e
/// cannot normally reach the trampoline with empty sources; this guard defends
/// the dispatch boundary against a hand-built / Undef / degenerate forcing.
fn forcing_missing_outcome() -> ComputeOutcome {
    let diagnostic = Diagnostic::error(
        "E_TransientForcingMissing: the forcing time-history carries no sources \
         (`sources` empty or absent), so there is no load to project onto the \
         modes and the mode-superposition transient is undefined; returning an \
         empty displacement history.",
    );
    ComputeOutcome::Completed {
        result: degenerate_displacement_history(),
        new_warm_state: None,
        cost_per_byte: None,
        diagnostics: vec![diagnostic],
        structured_detail: vec![],
    }
}

/// Build the degenerate short-circuit outcome for a `modal_result` input that
/// carries no usable modes (`modal_result` absent / `Value::Undef`, or a
/// `ModalResult` struct whose `modes` list is empty / absent): an
/// `E_TransientModalResultMissing` `Error` diagnostic plus a degenerate (empty
/// `t_samples` / `mode_coords`) `DisplacementTimeHistory` — no transient was
/// integrated. Mirrors [`forcing_missing_outcome`]; message-based diagnostic
/// (`code: None`) per design_decision #6, and no warm state is donated.
///
/// This guard closes the third silent-failure path in `run_transient_response`:
/// without it, the per-mode loop runs zero times and the trampoline returns a
/// structurally-valid but all-zero result that masks an upstream failed
/// `modal::free_vibration` node. Placed before the empty-forcing guard so that
/// a failed modal-analysis node (the root cause) is surfaced first.
fn modal_result_missing_outcome() -> ComputeOutcome {
    let diagnostic = Diagnostic::error(
        "E_TransientModalResultMissing: the modal result carries no modes \
         (`modal_result` absent/Undef or its `modes` list empty), so there are \
         no mode shapes to project the forcing onto and the mode-superposition \
         transient is undefined; returning an empty displacement history. This \
         typically indicates the upstream modal analysis (modal::free_vibration) \
         failed or was not yet evaluated.",
    );
    ComputeOutcome::Completed {
        result: degenerate_displacement_history(),
        new_warm_state: None,
        cost_per_byte: None,
        diagnostics: vec![diagnostic],
        structured_detail: vec![],
    }
}

/// Fetch field `name` from a StructureInstance `val` by reference (no clone);
/// `None` if `val` is not a StructureInstance or lacks the field. The borrowing
/// companion to [`field_or`], used by the transient trampolines to read forcing /
/// mode sub-values without cloning the whole field map.
fn field_ref<'a>(val: &'a Value, name: &str) -> Option<&'a Value> {
    if let Value::StructureInstance(data) = val {
        return data.fields.get(name);
    }
    None
}

/// The `modes` list of a `ModalResult` StructureInstance, by reference; an empty
/// slice if absent / mis-shaped.
fn modal_result_modes(modal_result: &Value) -> &[Value] {
    if let Value::StructureInstance(data) = modal_result
        && let Some(Value::List(modes)) = data.fields.get("modes")
    {
        return modes;
    }
    &[]
}

/// The input name a `Mode`'s decode diagnostics start with.
const MODE: &str = "Mode";

/// Read one `Mode`'s `shape` field (a `List<Vector3<Real>>`) into per-node
/// `[f64; 3]` displacements, each component dimensionless. A shape that is not
/// a list reads as empty: the mechanism solve degrades `shape` to `Undef`.
fn read_mode_shape(mode: &Value) -> Result<Vec<[f64; 3]>, InputDecodeError> {
    match field_ref(mode, "shape") {
        Some(Value::List(nodes)) => nodes
            .iter()
            .map(|node| read_vec3(node, MODE, Some("shape"), &dimensionless_spec()))
            .collect(),
        _ => Ok(Vec::new()),
    }
}

/// Per-mode node shapes Φᵢ of a `ModalResult` (one `Vec<[f64; 3]>` per mode).
/// Shared by [`solve_transient_response_trampoline`] (forcing projection) and
/// [`displacement_at_trampoline`] (reconstruction) — both form Φᵢ[node]·dir.
fn extract_mode_shapes(modal_result: &Value) -> Result<Vec<Vec<[f64; 3]>>, InputDecodeError> {
    modal_result_modes(modal_result)
        .iter()
        .map(read_mode_shape)
        .collect()
}

/// One `Mode`'s `(frequency_hz, damping_ratio)`: `frequency : Frequency` and
/// `damping_ratio : Real`, both required.
fn read_mode_params(mode: &Value) -> Result<(f64, f64), InputDecodeError> {
    let data = structure_fields(mode, MODE)?;
    Ok((
        required_field(data, MODE, "frequency", &frequency_spec())?,
        required_field(data, MODE, "damping_ratio", &dimensionless_spec())?,
    ))
}

/// The forcing sources of a `ForcingTimeHistory` StructureInstance, cloned; empty
/// if absent / mis-shaped. The step-14 guard distinguishes "empty-but-present"
/// (the `E_TransientForcingMissing` condition) from a well-formed source list.
fn extract_forcing_sources(forcing: &Value) -> Vec<Value> {
    match field_ref(forcing, "sources") {
        Some(Value::List(sources)) => sources.clone(),
        _ => Vec::new(),
    }
}

/// Resolve a forcing/query `location` string to a node index, geometry-free
/// (design-decision-3). A string that parses as a non-negative integer is an
/// explicit node index; any other string resolves to the fundamental-mode
/// (mode 0) antinode `dominant_antinode_index(Φ₀)` — the cantilever free-end
/// tip. The forcing projection and `displacement_at` share this resolver, so
/// "force at tip" / "query at tip" hit the same node.
///
/// CONTRACT (reviewer suggestion 4): an explicit numeric index that exceeds the
/// node count is INTENTIONALLY clamped to the last node (`idx.min(n_nodes − 1)`),
/// not rejected. Geometry-free resolution has no node table to validate an index
/// against, and clamping keeps both call sites total — they consume a bare
/// `usize` with no diagnostic channel threaded through. The v0.3 node-resolution
/// simplification is already escalated (design-decision-3); a full LocationId→
/// node topology (which could reject an out-of-range index) is deferred to the
/// Part type. Pinned by `resolve_location_node_clamps_out_of_range_index`.
fn resolve_location_node(location: &str, mode0_shape: &[[f64; 3]]) -> usize {
    if let Ok(idx) = location.trim().parse::<usize>() {
        return idx.min(mode0_shape.len().saturating_sub(1));
    }
    dominant_antinode_index(mode0_shape)
}

/// Resolve a modal query / forcing `location` **Value** to a mesh node,
/// dispatching on the runtime value type (task 4122 R3b *extends* task 3823 —
/// neither path is replaced):
///
/// * `Value::Selector(sv)` — the kernel-free carried-topology resolution MODE:
///   read the `CarriedTopology` the BUILD path baked into the echoed
///   `modal_result` (`carried_topology_from_result`), resolve the selector against
///   it (`resolve_against_carried_topology` → `nodes_for_faces`), then reduce the
///   resulting node-set to ONE representative — the peak-response node within the
///   queried face (`dominant_antinode_among` over `mode0_shape`). This is the
///   capability flip: when the global antinode is NOT on the queried face, the
///   resolved node differs from the 3823 fallback. **Honest fallback** — if the
///   `topology` field is absent / `Undef`, or the resolved node-set is empty,
///   resolve to the global fundamental antinode (`dominant_antinode_index`),
///   exactly as before. When the topology IS present but the selector fails to
///   resolve against it (a malformed predicate, or a non-`ByNormal` leaf the
///   carried topology can't answer), the dropped `QueryError` is surfaced via
///   `tracing::warn!` before the same antinode fallback, so a typo'd selector is
///   observable rather than silently mis-resolved (reviewer suggestion 2). No
///   structured `Diagnostic` is pushed; `E_EVAL_UNRESOLVED` stays R1a-owned.
/// * `Value::String(s)` — the task-3823 string/numeric resolver
///   ([`resolve_location_node`]): a numeric string is an explicit (clamped) index;
///   any other string → the fundamental antinode.
/// * any other spelling — the prior permissive `_ => ""` semantics (→ antinode).
///
/// `modal_result` is the echoed `ModalResult` (carrier of the `topology` field);
/// `mode0_shape` is mode-0's Φ used for every antinode / representative choice.
/// Shared by `displacement_at` and the transient forcing projection so
/// "force at <selector>" and "query at <selector>" resolve to the SAME node.
fn resolve_location_value(
    location: &Value,
    modal_result: Option<&Value>,
    mode0_shape: &[[f64; 3]],
) -> usize {
    if let Value::Selector(selector) = location {
        let resolved = modal_result
            .and_then(carried_topology_from_result)
            .and_then(
                |carried| match resolve_against_carried_topology(selector, &carried) {
                    Ok(faces) => {
                        dominant_antinode_among(&nodes_for_faces(&faces, &carried), mode0_shape)
                    }
                    // Observability (reviewer suggestion 2): the topology was PRESENT but the
                    // selector did not resolve against it — either a malformed predicate (bad
                    // `tol_rad`, degenerate face normal) or a leaf the carried topology cannot
                    // answer (non-`ByNormal` decline). Surface the dropped `QueryError` so a
                    // typo'd selector is observable rather than silently antinode-resolved.
                    // This is distinct from the absent-topology case
                    // (`carried_topology_from_result` → None), which is the documented, expected
                    // honest fallback and stays quiet.
                    Err(err) => {
                        tracing::warn!(
                            "modal location Selector did not resolve against the carried result \
                             topology ({err}); falling back to the fundamental antinode"
                        );
                        None
                    }
                },
            );
        // Honest fallback: topology absent / selector decline / empty node-set.
        return resolved.unwrap_or_else(|| dominant_antinode_index(mode0_shape));
    }
    let location_str = match location {
        Value::String(s) => s.as_str(),
        _ => "",
    };
    resolve_location_node(location_str, mode0_shape)
}

/// The input name a forcing source's decode diagnostics start with when its
/// kind is not yet known.
const FORCING_FUNCTION: &str = "ForcingFunction";

/// A forcing source with its invariant (time-independent) fields pre-extracted
/// once. Resolving each source into this form *before* the grid loop hoists the
/// per-source field reads — and, for `Sampled`, the `Vec<f64>` table — out of
/// the per-timestep sampler, so [`ForcingSampler::sample`] does only
/// arithmetic.
struct ResolvedForcing {
    /// The `direction : Vector3<Dimensionless>` the source pushes along.
    direction: [f64; 3],
    sampler: ForcingSampler,
}

/// The closed-form sampler family of the θ-solver
/// (`reify-stdlib::modal::transient`), one variant per `ForcingFunction`
/// conformer, with its fields in SI.
enum ForcingSampler {
    Step {
        magnitude: f64,
        start_time: f64,
    },
    Harmonic {
        amplitude: f64,
        frequency: f64,
        phase: f64,
    },
    Impulse {
        impulse: f64,
        time: f64,
    },
    Sampled {
        times: Vec<f64>,
        forces: Vec<f64>,
    },
}

impl ResolvedForcing {
    /// Resolve one source, each field read through the spec its declaration
    /// in `modal_analysis.ri` names. Loads stay quiet (B6): an `Undef` source,
    /// or one with an unresolved field, is `None` and contributes no force. A
    /// defined non-structure is not a `ForcingFunction`, and a conformer with
    /// no sampler is an unsupported kind.
    fn from_value(source: &Value) -> Result<Option<Self>, InputDecodeError> {
        if matches!(source, Value::Undef) {
            return Ok(None);
        }
        match Self::from_fields(structure_fields(source, FORCING_FUNCTION)?) {
            Err(err) if err.is_unresolved() => Ok(None),
            resolved => resolved.map(Some),
        }
    }

    fn from_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        let sampler = match data.type_name.as_str() {
            "StepForce" => ForcingSampler::Step {
                magnitude: required_field(data, "StepForce", "magnitude", &force_spec())?,
                start_time: required_field(data, "StepForce", "start_time", &time_spec())?,
            },
            "HarmonicForce" => ForcingSampler::Harmonic {
                amplitude: required_field(data, "HarmonicForce", "amplitude", &force_spec())?,
                frequency: required_field(data, "HarmonicForce", "frequency", &frequency_spec())?,
                phase: required_field(data, "HarmonicForce", "phase", &angle_spec())?,
            },
            "ImpulseForce" => ForcingSampler::Impulse {
                impulse: required_field(data, "ImpulseForce", "impulse", &impulse_spec())?,
                time: required_field(data, "ImpulseForce", "time", &time_spec())?,
            },
            "SampledForce" => ForcingSampler::Sampled {
                times: required_list(data, "SampledForce", "time_samples", &time_spec())?,
                forces: required_list(data, "SampledForce", "force_samples", &force_spec())?,
            },
            kind => {
                return Err(InputDecodeError::new(
                    FORCING_FUNCTION,
                    None,
                    DecodeFailure::UnsupportedKind {
                        kind: kind.to_string(),
                    },
                ));
            }
        };
        let kind = sampler.structure();
        let direction = read_vec3(
            required_value(data, kind, "direction")?,
            kind,
            Some("direction"),
            &dimensionless_spec(),
        )?;
        Ok(Self { direction, sampler })
    }
}

/// The required list field `key` of `data`, each entry read through `spec`.
fn required_list(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
    spec: &crate::arg_acceptance::ArgSpec,
) -> Result<Vec<f64>, InputDecodeError> {
    read_list(required_value(data, input, key)?, input, Some(key), spec)
}

impl ForcingSampler {
    /// The `ForcingFunction` conformer this sampler was read from.
    fn structure(&self) -> &'static str {
        match self {
            ForcingSampler::Step { .. } => "StepForce",
            ForcingSampler::Harmonic { .. } => "HarmonicForce",
            ForcingSampler::Impulse { .. } => "ImpulseForce",
            ForcingSampler::Sampled { .. } => "SampledForce",
        }
    }

    /// Scalar forcing `p_src(t)` from the pre-extracted fields — pure arithmetic
    /// over the closed-form samplers, no field lookups. `dt` is the uniform grid
    /// step (only the `Impulse` discrete-pulse approximation needs it).
    fn sample(&self, t: f64, dt: f64) -> f64 {
        match self {
            ForcingSampler::Step {
                magnitude,
                start_time,
            } => step_force_at(*magnitude, *start_time, t),
            ForcingSampler::Harmonic {
                amplitude,
                frequency,
                phase,
            } => harmonic_force_at(*amplitude, *frequency, *phase, t),
            ForcingSampler::Impulse { impulse, time } => impulse_force_at(*impulse, *time, t, dt),
            ForcingSampler::Sampled { times, forces } => sampled_force_at(times, forces, t),
        }
    }
}

// ---------------------------------------------------------------------------
// Task λ: TransientCache warm-state (mirrors ModalAnalysisCache / κ pattern)
// ---------------------------------------------------------------------------

/// Warm-state payload donated by the transient-response trampoline (task λ):
/// the cache key plus the forcing-independent setup it certifies — the uniform
/// time grid and per-mode prepared integrators. Recovered on the next
/// invocation via `downcast_ref` and reused only when the incoming request's
/// [`TransientCacheKey`] matches — i.e. the cached grid and integrator
/// coefficients are still valid for the new `(t_start, t_end, dt, modes)`.
///
/// Caching the prepared integrators lets a forcing-only re-evaluation (the
/// PRD §7.8 / §9.1 input-shaping workload) skip coefficient derivation and
/// run only the forcing projection + ODE recurrence — "only re-integrate the
/// ODE" in the PRD §9.1 sense.
#[derive(Clone)]
pub(crate) struct TransientCache {
    /// The forcing-independent determinants the cached `grid` + `prepared`
    /// were built for.
    pub(crate) key: TransientCacheKey,
    /// Uniform time grid `[t_start, t_start+dt, …]` — rebuilt from `key`
    /// determinants but cached to avoid re-deriving the `floor` count.
    pub(crate) grid: Vec<f64>,
    /// Per-mode prepared integrators, one per mode in the cached `ModalResult`.
    /// Each carries the Duhamel coefficients or the Newmark `(ω, ζ)` marker.
    pub(crate) prepared: Vec<PreparedIntegrator>,
}

impl TransientCache {
    /// Estimated retained size of this cache in bytes: the grid `f64`s plus
    /// per-mode `PreparedIntegrator` structs (each ≈ `DuhamelCoeffs` at 64 B)
    /// plus the flat key scalars + Vec overhead. Drives both the
    /// [`OpaqueState`] size hint (pool LRU budgeting) and the donated
    /// `cost_per_byte`. Always > 0, so the `cost_per_byte` reciprocal is
    /// well-defined.
    fn estimated_size_bytes(&self) -> usize {
        let grid_bytes = self.grid.len() * std::mem::size_of::<f64>();
        let prepared_bytes = self.prepared.len() * std::mem::size_of::<PreparedIntegrator>();
        // key: 3 f64s + Vec<(f64,f64)> — approximate the Vec payload.
        let key_bytes =
            3 * std::mem::size_of::<f64>() + self.key.modes.len() * 2 * std::mem::size_of::<f64>();
        (grid_bytes + prepared_bytes + key_bytes).max(1)
    }

    /// Wrap this cache in an [`OpaqueState`] for donation to the warm-state
    /// pool, sized by [`estimated_size_bytes`](Self::estimated_size_bytes).
    ///
    /// Returns that `size_bytes` alongside the state so the caller can derive
    /// `cost_per_byte` from the same measurement — the payload is walked
    /// exactly once per donation rather than again inside this method.
    pub(crate) fn into_opaque_state(self) -> (OpaqueState, usize) {
        let size = self.estimated_size_bytes();
        (OpaqueState::new(self, size), size)
    }
}

/// Result of the in-crate transient core [`run_transient_response`]: the
/// engine-facing [`ComputeOutcome`] plus a white-box `reused_setup` flag the
/// unit tests assert cache amortization against (the public `ComputeFn`
/// returns only the outcome). Mirrors [`ModalTrampolineRun`].
pub(crate) struct TransientTrampolineRun {
    /// The compute outcome the public trampoline returns.
    pub(crate) outcome: ComputeOutcome,
    /// `true` iff this run reused a cached [`TransientCache`] grid + prepared
    /// integrators rather than recomputing them. Observable only in-crate
    /// (amortization tests); the public `ComputeFn` discards it, hence
    /// `allow(dead_code)`.
    #[allow(dead_code)]
    pub(crate) reused_setup: bool,
}

/// The stdlib fn [`run_transient_response`] implements, named in its decode
/// diagnostics.
const TRANSIENT_RESPONSE: &str = "transient_response";

impl TransientTrampolineRun {
    /// The run that fails `transient_response` on a decode error.
    fn decode_failed(err: InputDecodeError) -> Self {
        Self {
            outcome: err.into_failed(TRANSIENT_RESPONSE),
            reused_setup: false,
        }
    }
}

/// `transient_response`'s `(t_start, t_end, dt)`, each read as a Time.
fn read_time_window(value_inputs: &[Value]) -> Result<(f64, f64, f64), InputDecodeError> {
    let time = |index: usize, input: &'static str| {
        read_positional(positional(value_inputs, index, input)?, input, &time_spec())
    };
    Ok((time(2, "t_start")?, time(3, "t_end")?, time(4, "dt")?))
}

/// In-crate transient core behind [`solve_transient_response_trampoline`],
/// adding the task-λ warm-state cache — reuse the pre-derived grid + per-mode
/// integrators across calls whose [`TransientCacheKey`] matches — on top of
/// the forcing-projection + mode-superposition pipeline. Returns a
/// [`TransientTrampolineRun`] so in-crate tests can also observe whether the
/// setup was reused; the public trampoline takes only `.outcome`.
///
/// Cache behaviour (mirrors `run_modal_analysis` / task κ):
/// - Empty-forcing guard and degenerate-grid guard short-circuit WITHOUT
///   donating a cache (those paths cannot form a valid `TransientCache`).
/// - A cold call (no prior, or a key MISS) builds the grid + prepared
///   integrators fresh and donates them.
/// - A warm hit (key HIT) reuses the cached `grid + prepared` and re-runs
///   only the forcing projection + ODE recurrence for each mode.
///
/// Cancellation (between-modes granularity, PRD §6):
/// - Entry checkpoint — cancel before any work.
/// - Per-mode poll at the top of each integration loop step.
///
/// Finer within-mode per-timestep polling is a localized future refinement
/// (would thread a probe closure into `integrate_prepared`, keeping
/// `reify-stdlib` dependency-free).
///
/// CONVENTION (post-32218afeb6): all field reads use borrowed `&str` literal
/// keys (e.g. `field_ref(mode, "frequency")`), NOT `.get(&"x".to_string())`.
pub(crate) fn run_transient_response(
    value_inputs: &[Value],
    prior_warm_state: Option<&OpaqueState>,
    cancellation: &CancellationHandle,
) -> TransientTrampolineRun {
    // ── (0) entry cancellation checkpoint ────────────────────────────────────
    // Coarse cooperative cancellation (PRD §6): poll at entry + per-mode, mirroring
    // run_modal_analysis's entry + pre-eigensolve polls. Finer within-mode
    // per-timestep polling would require threading a probe closure into
    // integrate_prepared (keeping reify-stdlib dependency-free) — a localized
    // future refinement.
    if cancellation.is_cancelled() {
        return TransientTrampolineRun {
            outcome: ComputeOutcome::Cancelled,
            reused_setup: false,
        };
    }

    // value_inputs = [modal_result, forcing, t_start, t_end, dt]
    let modal_result = value_inputs.first().cloned().unwrap_or(Value::Undef);
    let forcing = value_inputs.get(1).cloned().unwrap_or(Value::Undef);
    let (t_start, t_end, dt) = match read_time_window(value_inputs) {
        Ok(window) => window,
        Err(err) => return TransientTrampolineRun::decode_failed(err),
    };

    // ── (1) missing-modal-result guard ───────────────────────────────────────
    // modal_result is the primary positional input: Undef / non-ModalResult /
    // ModalResult with empty modes all yield &[] from modal_result_modes, which
    // would silently produce a zero-displacement history by summing over zero
    // modes. Fire this guard first (even when forcing is also empty) so the
    // diagnostic points at the root cause — the upstream modal solve — rather
    // than the secondary empty-forcing symptom. Mirrors forcing_missing_outcome.
    if modal_result_modes(&modal_result).is_empty() {
        return TransientTrampolineRun {
            outcome: modal_result_missing_outcome(),
            reused_setup: false,
        };
    }

    // ── (2) empty-forcing guard (no cache — mirrors density guard) ────────────
    let sources = extract_forcing_sources(&forcing);
    if sources.is_empty() {
        return TransientTrampolineRun {
            outcome: forcing_missing_outcome(),
            reused_setup: false,
        };
    }

    // ── (3) extract per-mode (frequency_hz, damping_ratio, shape) ────────────
    // Shapes are extracted fresh every call (they feed only the always-recomputed
    // forcing projection, not the cached coefficients; the echoed modal_result
    // supplies them, so a key match over (freq, zeta, dt, t_range) fully certifies
    // the cached payload — mode shapes are explicitly excluded from the key).
    let modes = modal_result_modes(&modal_result);
    let shapes = match extract_mode_shapes(&modal_result) {
        Ok(shapes) => shapes,
        Err(err) => return TransientTrampolineRun::decode_failed(err),
    };

    // Collect (frequency_hz, damping_ratio) pairs for the cache key; also used
    // to compute omega below.
    let mode_params: Vec<(f64, f64)> = match modes.iter().map(read_mode_params).collect() {
        Ok(params) => params,
        Err(err) => return TransientTrampolineRun::decode_failed(err),
    };

    // ── (4) cache lookup: try to reuse the grid + prepared integrators ────────
    // Key excludes `forcing` (cheap-varying) and mode shapes (not needed by
    // the coefficients); see TransientCacheKey docs.
    let key = TransientCacheKey::new(t_start, t_end, dt, mode_params.clone());
    let prior_cache = prior_warm_state.and_then(|s| s.downcast_ref::<TransientCache>());
    let (grid, prepared, reused_setup) = match prior_cache {
        Some(cache) if cache.key.matches(&key) => {
            // HIT: reuse the cached grid + integrators (Clone only on confirmed hit).
            (cache.grid.clone(), cache.prepared.clone(), true)
        }
        _ => {
            // MISS (or no prior): build grid + prepare integrators fresh.
            let grid = uniform_time_grid(t_start, t_end, dt);
            // Degenerate-grid guard (no cache — grid is empty if params are malformed).
            if grid.is_empty() {
                let diagnostic = Diagnostic::error(format!(
                    "E_TransientTimeGridDegenerate: the transient time parameters are \
                     degenerate (t_start = {t_start}, t_end = {t_end}, dt = {dt}); a \
                     uniform time grid requires dt > 0 and t_end ≥ t_start, so no \
                     timesteps were generated and an empty displacement history is \
                     returned.",
                ));
                return TransientTrampolineRun {
                    outcome: ComputeOutcome::Completed {
                        result: degenerate_displacement_history(),
                        new_warm_state: None,
                        cost_per_byte: None,
                        diagnostics: vec![diagnostic],
                        structured_detail: vec![],
                    },
                    reused_setup: false,
                };
            }
            let prepared: Vec<PreparedIntegrator> = mode_params
                .iter()
                .map(|&(freq, zeta)| {
                    let omega = 2.0 * PI * freq;
                    prepare_modal_integrator(omega, zeta, &grid)
                })
                .collect();
            (grid, prepared, false)
        }
    };

    // ── (5) forcing projection (always, even on a cache HIT) ─────────────────
    // Per source: resolve node, direction, sample p_src(tⱼ) over the grid.
    let mode0_shape: &[[f64; 3]] = shapes.first().map(Vec::as_slice).unwrap_or(&[]);
    struct SourceProjection {
        node: usize,
        dir: [f64; 3],
        samples: Vec<f64>,
    }
    let mut projections: Vec<SourceProjection> = Vec::with_capacity(sources.len());
    for src in &sources {
        let resolved = match ResolvedForcing::from_value(src) {
            Ok(Some(resolved)) => resolved,
            Ok(None) => continue,
            Err(err) => return TransientTrampolineRun::decode_failed(err),
        };
        // Dispatch on the `at` Value: String → 3823 resolver; Selector →
        // carried-topology resolution against the ModalResult's topology field
        // → representative node (task 4122 R3b). Shares resolve_location_value
        // with displacement_at so "force at <sel>" / "query at <sel>" agree.
        let node = match field_ref(src, "at") {
            Some(at_val) => resolve_location_value(at_val, Some(&modal_result), mode0_shape),
            None => resolve_location_node("", mode0_shape),
        };
        let samples = grid
            .iter()
            .map(|&t| resolved.sampler.sample(t, dt))
            .collect();
        projections.push(SourceProjection {
            node,
            dir: resolved.direction,
            samples,
        });
    }

    // ── (6) per-mode integration (+ cancellation poll between modes) ──────────
    let mut mode_coords: Vec<Value> = Vec::with_capacity(modes.len());
    for (i, (_freq, zeta)) in mode_params.iter().enumerate() {
        // Between-modes cancellation poll (PRD §6 "between modes (per timestep)").
        if cancellation.is_cancelled() {
            return TransientTrampolineRun {
                outcome: ComputeOutcome::Cancelled,
                reused_setup: false,
            };
        }

        let shape_i: &[[f64; 3]] = shapes.get(i).map(Vec::as_slice).unwrap_or(&[]);
        let omega = 2.0 * PI * mode_params[i].0;
        let _ = (zeta, omega); // used via prepared[i] below

        let mut f_i = vec![0.0_f64; grid.len()];
        for p in &projections {
            let phi = shape_i.get(p.node).copied().unwrap_or([0.0; 3]);
            let coeff = phi[0] * p.dir[0] + phi[1] * p.dir[1] + phi[2] * p.dir[2];
            if coeff == 0.0 {
                continue;
            }
            for (slot, &p_t) in f_i.iter_mut().zip(p.samples.iter()) {
                *slot += coeff * p_t;
            }
        }

        // Use the (reused or fresh) prepared integrator — no coefficient re-derivation.
        let coords = if let Some(prep) = prepared.get(i) {
            integrate_prepared(prep, &grid, &f_i, 0.0, 0.0)
        } else {
            // Fallback for a mode count mismatch (shouldn't happen on a proper HIT,
            // but degrade gracefully rather than panic).
            solve_modal_response(omega, mode_params[i].1, &grid, &f_i, 0.0, 0.0).coords
        };
        mode_coords.push(Value::List(coords.into_iter().map(Value::Real).collect()));
    }

    // ── (7) shape the DisplacementTimeHistory ────────────────────────────────
    let t_samples = Value::List(
        grid.iter()
            .map(|&t| Value::Scalar {
                si_value: t,
                dimension: DimensionVector::TIME,
            })
            .collect(),
    );
    let fields: PersistentMap<String, Value> = [
        ("part".to_string(), placeholder_part()),
        ("modal_result".to_string(), modal_result),
        ("t_samples".to_string(), t_samples),
        ("mode_coords".to_string(), Value::List(mode_coords)),
    ]
    .into_iter()
    .collect();
    let result = Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "DisplacementTimeHistory".to_string(),
        version: 1,
        fields,
    }));

    // ── (8) donate the grid + prepared integrators as warm state (task λ) ─────
    let cache = TransientCache {
        key,
        grid,
        prepared,
    };
    let (state, size_bytes) = cache.into_opaque_state();
    let cost_per_byte = if size_bytes > 0 {
        Some(1.0 / size_bytes as f64)
    } else {
        None
    };
    let outcome = ComputeOutcome::Completed {
        result,
        new_warm_state: Some(state),
        cost_per_byte,
        diagnostics: Vec::new(),
        structured_detail: vec![],
    };
    TransientTrampolineRun {
        outcome,
        reused_setup,
    }
}

/// `@optimized("modal::transient_response")` public `ComputeFn` (task ι;
/// registered in `compute_targets::mod`).
///
/// Mode-superposition transient solve (PRD §5.3 / §10 task ι):
///   1. read `t_start/t_end/dt`, build the uniform grid (`uniform_time_grid`);
///   2. read each mode's `(ω = 2π·frequency, ζ = damping_ratio, Φ shape)`;
///   3. per forcing source: resolve its node (`resolve_location_node`), read its
///      direction, and sample its scalar `p_src(tⱼ)` (`ForcingSampler::sample`,
///      its invariant fields pre-resolved once per source);
///   4. project onto each mode: `f_i[j] = Σ_src (Φ_i[node]·dir)·p_src(tⱼ)`;
///   5. integrate each decoupled SDOF mode (`solve_modal_response`) → ξ_i(tⱼ);
///   6. shape the `DisplacementTimeHistory`, echoing the input `ModalResult` so
///      `displacement_at` can read each Φᵢ without re-running the eigensolve.
///
/// No warm state is donated — ι owns fn+dispatch; warm-state caching is λ's job —
/// mirroring [`no_mass_matrix_outcome`]. The empty-forcing guard
/// (`E_TransientForcingMissing`) lands in step-14.
pub fn solve_transient_response_trampoline(
    value_inputs: &[Value],
    _realization_inputs: &[RealizationReadHandle],
    _options: &Value,
    prior_warm_state: Option<&OpaqueState>,
    cancellation: &CancellationHandle,
) -> ComputeOutcome {
    run_transient_response(value_inputs, prior_warm_state, cancellation).outcome
}

/// `@optimized("modal::displacement_at")` public `ComputeFn` (task ι; registered
/// in `compute_targets::mod`).
///
/// Lazy single-location modal-superposition reconstruction (PRD §5.2):
///   1. resolve the query `location` to a node (`resolve_location_node`: numeric
///      string → explicit index, else the fundamental antinode over mode-0 Φ);
///   2. read the query `direction` and form each mode's projection coefficient
///      `coeff_i = Φ_i[node]·direction` (from the echoed `ModalResult`);
///   3. recombine with the stored modal coordinates:
///      `u(tⱼ) = Σ_i coeff_i · mode_coords[i][j]` (`reconstruct_series`).
///
/// Lazy: only the queried node's time series is reconstructed — the full
/// `n_nodes × n_times` displacement field is never materialized. Unlike the other
/// modal trampolines this returns a non-struct value: a `Value::List` of
/// LENGTH-dimensioned `Value::Scalar`s in SI metres (PRD §5.2) — Length, not a
/// bare Real, since #6094; WHY the reconstruction is metres is derived at the
/// declaration, `reify-compiler/stdlib/modal_analysis.ri` ::
/// `displacement_at`. No warm state is donated (ι owns fn+dispatch; caching is
/// λ's job).
pub fn displacement_at_trampoline(
    value_inputs: &[Value],
    _realization_inputs: &[RealizationReadHandle],
    _options: &Value,
    _prior_warm_state: Option<&OpaqueState>,
    _cancellation: &CancellationHandle,
) -> ComputeOutcome {
    // value_inputs = [history, location, direction] (pre-2 signature).
    let history = match value_inputs.first() {
        Some(h) => h,
        None => return displacement_series_outcome(Vec::new()),
    };
    match reconstruct_displacement_at(history, value_inputs) {
        Ok(series) => displacement_series_outcome(series),
        Err(err) => err.into_failed(DISPLACEMENT_AT),
    }
}

/// The stdlib fn [`displacement_at_trampoline`] implements, named in its
/// decode diagnostics.
const DISPLACEMENT_AT: &str = "displacement_at";

/// The queried node's displacement series `u(tⱼ)` of `history`, in SI metres.
fn reconstruct_displacement_at(
    history: &Value,
    value_inputs: &[Value],
) -> Result<Vec<f64>, InputDecodeError> {
    let location = value_inputs.get(1);
    let direction = read_vec3(
        positional(value_inputs, 2, "direction")?,
        "direction",
        None,
        &dimensionless_spec(),
    )?;

    // The echoed ModalResult carries both the per-mode node shapes Φᵢ (Φᵢ[node]
    // supplies each projection coefficient) and — task 4122 R3b — the `topology`
    // field a `Selector` location resolves against. Borrowed off the history.
    let modal_result = field_ref(history, "modal_result");
    let shapes = match modal_result {
        Some(mr) => extract_mode_shapes(mr)?,
        None => Vec::new(),
    };
    let mode0_shape: &[[f64; 3]] = shapes.first().map(Vec::as_slice).unwrap_or(&[]);
    // Dispatch on the location Value: String → 3823 resolver; Selector → carried-
    // topology resolution → representative node; absent → permissive antinode.
    let node = match location {
        Some(loc) => resolve_location_value(loc, modal_result, mode0_shape),
        None => resolve_location_node("", mode0_shape),
    };

    // coeff_i = Φ_i[node]·direction (only the queried node is touched per mode).
    let coeffs: Vec<f64> = shapes
        .iter()
        .map(|shape_i| {
            let phi = shape_i.get(node).copied().unwrap_or([0.0; 3]);
            phi[0] * direction[0] + phi[1] * direction[1] + phi[2] * direction[2]
        })
        .collect();

    // The stored modal-coordinate matrix ξ_i(tⱼ) as Vec<Vec<f64>> (List<List<Real>>).
    let mode_coords: Vec<Vec<f64>> = match field_ref(history, "mode_coords") {
        Some(Value::List(series)) => series
            .iter()
            .map(|coords| {
                read_list(
                    coords,
                    "DisplacementTimeHistory",
                    Some("mode_coords"),
                    &dimensionless_spec(),
                )
            })
            .collect::<Result<_, _>>()?,
        _ => Vec::new(),
    };

    Ok(reconstruct_series(&coeffs, &mode_coords))
}

/// Wrap a reconstructed displacement series in a `ComputeOutcome::Completed`
/// carrying a `Value::List` of LENGTH-dimensioned `Value::Scalar`s in SI metres
/// (PRD §5.2) — the non-struct result shape unique to `displacement_at`, and the
/// runtime counterpart of the `-> List<Length>` declaration at
/// `stdlib/modal_analysis.ri` (#6094). No warm state / diagnostics (ι donates
/// neither).
fn displacement_series_outcome(series: Vec<f64>) -> ComputeOutcome {
    ComputeOutcome::Completed {
        result: Value::List(crate::compute_targets::scalar_list(
            &series,
            DimensionVector::LENGTH,
        )),
        new_warm_state: None,
        cost_per_byte: None,
        diagnostics: Vec::new(),
        structured_detail: vec![],
    }
}

/// Read the per-material hysteretic loss factor η off a material value.
///
/// `Some(η)` means "this material conforms to `trait Damped`
/// (`param loss_factor : Real`, `crates/reify-compiler/stdlib/materials_fea.ri`,
/// task #6877) and here is its loss factor". `None` means "this material does
/// NOT carry a usable loss factor" — which is the trigger for the
/// `E_ModalDampingMaterialNotDamped` rejection in [`run_modal_analysis`], not a
/// value to substitute a default for.
///
/// NON-DEFENSIVE ON PURPOSE. The `ElasticMaterial` decoder treats a missing
/// `youngs_modulus` / `poisson_ratio` as a malformed input, because the
/// type-checker guarantees both on any real `ElasticMaterial`. Here the
/// absence is the signal, and that is measured:
/// `modal_analysis(material : ElasticMaterial, …)` does NOT require `Damped`, so
/// a `structure def PlainSteel : ElasticMaterial { … }` type-checks, evaluates
/// clean, and reaches this fn with no `loss_factor` at all. The absence is a
/// real, reachable, author-caused condition and IS the signal — folding it to
/// `0.0` would reconstruct exactly the silent ζ = 0 that PRD §C6 forbids.
///
/// The `Option` also keeps a genuinely-undamped CONFORMER (`loss_factor = 0.0` →
/// `Some(0.0)`, accepted) distinct from a NON-conformer (`None`, rejected) — a
/// distinction a bare `f64` cannot carry.
///
/// `loss_factor : Real` reads through `dimensionless_spec` at
/// `Damped.loss_factor`, under the one refusal rule: a present value the spec
/// refuses (a dimensioned `Scalar`, a non-number) is an `Err` naming that path,
/// never a silent non-conformer, and an `Undef` one is unresolved. A negative
/// or non-finite η is `None` — `trait Damped`'s `constraint loss_factor >= 0`
/// is the CHECK-time gate on the author surface, but a hand-built runtime value
/// can carry a NaN past it, and a NaN ζ must not reach `Mode.damping_ratio`.
fn extract_loss_factor(material: &Value) -> Result<Option<f64>, InputDecodeError> {
    let Value::StructureInstance(data) = material else {
        return Ok(None);
    };
    match required_field(data, "Damped", "loss_factor", &dimensionless_spec()) {
        Ok(eta) => Ok((eta.is_finite() && eta >= 0.0).then_some(eta)),
        Err(InputDecodeError {
            failure: DecodeFailure::Missing,
            ..
        }) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Extract the eigensolver knobs `(n_modes, tol, max_iters, sigma)` from a
/// `ModalOptions` StructureInstance, falling back to the PRD §4.3 defaults
/// (`n_modes = 10`, `tol = 1e-9`, `max_iters = 200`, `sigma = 0`) when the value
/// is not a StructureInstance or a field is missing / malformed. Mirrors
/// buckling's `extract_buckling_options`.
///
/// # σ is in EIGENVALUE (λ) space
///
/// The returned σ is in the space [`EigenSolverOptions::sigma`] and
/// [`EigenSolverResult::shift`] document, whose rustdoc makes unit conversion
/// the CALLER's job. The author writes `ModalOptions.shift_frequency` in Hz, so
/// THIS is the declared Hz → λ crossing (INV-AD-4): σ =
/// [`frequency_hz_to_eigenvalue`] of the value [`extract_shift_frequency_hz`]
/// accepts.
///
/// `tol` — declared `param tol : Real` — reads [`Value::Real`] only: a literal
/// `tol: 1` arrives as [`Value::Int`] and silently becomes the 1e-9 default.
/// Left open deliberately and filed as a follow-up, which should also audit
/// `n_modes`/`max_iters` for the mirror-image [`Value::Real`] spelling.
fn extract_eigen_knobs(val: &Value) -> (usize, f64, usize, f64) {
    let default_n_modes = 10_usize;
    let default_tol = 1e-9_f64;
    let default_max_iters = 200_usize;
    let default_sigma = 0.0_f64;

    let data = match val {
        Value::StructureInstance(d) => d,
        _ => {
            return (
                default_n_modes,
                default_tol,
                default_max_iters,
                default_sigma,
            );
        }
    };
    let n_modes = match data.fields.get("n_modes") {
        Some(Value::Int(n)) => (*n).max(1) as usize,
        _ => default_n_modes,
    };
    let tol = match data.fields.get("tol") {
        Some(Value::Real(r)) if r.is_finite() && *r > 0.0 => *r,
        _ => default_tol,
    };
    let max_iters = match data.fields.get("max_iters") {
        Some(Value::Int(n)) => (*n).max(1) as usize,
        _ => default_max_iters,
    };
    let sigma = frequency_hz_to_eigenvalue(extract_shift_frequency_hz(val));
    (n_modes, tol, max_iters, sigma)
}

/// The author's `ModalOptions.shift_frequency` in Hz — the SINGLE reader of that
/// field. Only a `Scalar<Frequency>` whose λ = (2π·f)² is finite is accepted;
/// anything else (missing field, non-StructureInstance, a bare `Real`/`Int`, a
/// dimensionless or angular-velocity `Scalar`, a non-finite f, or a finite f
/// whose square overflows) is the `0.0` default, so every σ this yields is
/// finite. A bare number or a rad/s value is not Hz, so reading one would be a
/// silent 2π / 4π² error that returns a plausible spectrum from the wrong band;
/// the ctor gate already rejects those shapes at compile time.
fn extract_shift_frequency_hz(options: &Value) -> f64 {
    let Value::StructureInstance(data) = options else {
        return 0.0;
    };
    match data.fields.get("shift_frequency") {
        Some(Value::Scalar {
            si_value,
            dimension,
        }) if *dimension == DimensionVector::FREQUENCY
            && frequency_hz_to_eigenvalue(*si_value).is_finite() =>
        {
            *si_value
        }
        _ => 0.0,
    }
}

/// Extract the unit excitation `reference_direction` (along which per-mode
/// participation mass is projected) from a `ModalOptions` StructureInstance.
/// Reads the `Value::Vector` field's three components as dimensionless numbers
/// at `ModalOptions.reference_direction` and normalizes to a unit vector —
/// realizing the `reference_direction.norm() > 0` invariant deferred from the
/// structure-def to this trampoline (the `reference_direction` field note on
/// `structure def ModalOptions`, modal_analysis.ri — cited by name, not by
/// line: that block has moved twice since the line range originally written
/// here). A missing / non-vector / degenerate (zero-norm) direction falls back
/// to the slender bending default `[0, 0, 1]`.
fn extract_reference_direction(options: &Value) -> Result<[f64; 3], InputDecodeError> {
    const BENDING: [f64; 3] = [0.0, 0.0, 1.0];
    let Value::StructureInstance(data) = options else {
        return Ok(BENDING);
    };
    let raw = match data.fields.get("reference_direction") {
        Some(direction @ Value::Vector(items)) if items.len() == 3 => read_vec3(
            direction,
            "ModalOptions",
            Some("reference_direction"),
            &dimensionless_spec(),
        )?,
        _ => return Ok(BENDING),
    };
    let norm = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2]).sqrt();
    Ok(if norm > 0.0 {
        [raw[0] / norm, raw[1] / norm, raw[2] / norm]
    } else {
        BENDING
    })
}

/// How a `DampingDescriptor` value classifies against the refinements this
/// trampoline implements.
#[derive(Debug, Clone, PartialEq)]
enum DampingKind {
    /// No `damping` field, or a non-`StructureInstance` options value.
    /// Undamped, and silent: the caller declared no damping intent.
    Absent,
    /// An explicit `NoDamping` marker. Undamped, and silent: the caller
    /// declared an undamped model and got one. Kept distinct from [`Self::Absent`]
    /// because the two are different author intents even though both give ζ = 0.
    NoDamping,
    /// `RayleighDamping { alpha, beta }` — ζ_i = (α + β·ω_i²)/(2·ω_i).
    Rayleigh { alpha: f64, beta: f64 },
    /// `MaterialDamping { extra }` — selects the MODAL-STRAIN-ENERGY value
    /// source for `Mode.damping_ratio` (task #6878). The closed form and its
    /// derivation are owned by `structure def MaterialDamping`
    /// (`crates/reify-compiler/stdlib/modal_analysis.ri`) and PRD §C5; the
    /// near-zero-ω floor is owned by `total_damping_ratio`. This variant only
    /// SELECTS the value source — it neither evaluates it nor floors it — so
    /// neither is restated here.
    ///
    /// `extra` is the classified ADDITIVE companion descriptor, carried rather
    /// than pre-flattened to an `(α, β)` pair: the stdlib types that slot as the
    /// trait `DampingDescriptor`, so it accepts refinements this trampoline does
    /// not implement, and flattening would lose the difference between "the
    /// author declared no companion" and "the author declared one we dropped"
    /// (INV-SF-3, the same lossy-view defect #6875 split this classifier out
    /// of the old `(α, β)`-only read to fix).
    ///
    /// ζ_material is deliberately NOT carried here. This classifier only ever
    /// sees a `ModalOptions` value, and the loss factor η lives on the
    /// MATERIAL (`trait Damped { param loss_factor : Real }`,
    /// `crates/reify-compiler/stdlib/materials_fea.ri`, task #6877) — it is read
    /// separately by the producer via [`extract_loss_factor`]. Putting η in this
    /// variant would require the classifier to take an input it has no business
    /// knowing about.
    Material { extra: Box<DampingKind> },
    /// A `DampingDescriptor` refinement this trampoline does not implement,
    /// carrying its runtime `type_name` so the producer can name it in a
    /// diagnostic instead of silently substituting zero (INV-SF-3).
    Unsupported(String),
}

/// Classify the `damping` field of a `ModalOptions` StructureInstance.
///
/// A missing `damping` field, a `Value::Undef` payload, a non-structure payload,
/// and a non-structure `val` all classify as [`DampingKind::Absent`]. This
/// wrapper owns only that field lookup; the type-name discrimination itself is
/// [`classify_descriptor`].
fn classify_damping(val: &Value) -> Result<DampingKind, InputDecodeError> {
    let Value::StructureInstance(data) = val else {
        return Ok(DampingKind::Absent);
    };
    let Some(damping) = data.fields.get("damping") else {
        return Ok(DampingKind::Absent);
    };
    classify_descriptor(damping)
}

/// Classify a `DampingDescriptor` VALUE (not the options wrapping it).
///
/// The discriminator is the runtime `type_name`, matching the SIR-α nominal
/// type-tag the structure-defs document. A non-`StructureInstance` value —
/// including `Value::Undef` — classifies as [`DampingKind::Absent`], which is
/// what makes a malformed or defaulted-away descriptor silent rather than an
/// invented `NoDamping`.
///
/// This is the single extension point: a new descriptor adds ONE arm here and
/// both the FEA ([`run_modal_analysis`]) and mechanism ([`run_mechanism_modal`])
/// producers inherit it — neither may re-implement the type-name match. The
/// damped-modal-bonded-heterogeneous PRD's `MaterialDamping` has LANDED as
/// exactly that one arm (task #6878).
///
/// The fn is RECURSIVE by design: `MaterialDamping.extra` is itself a
/// `DampingDescriptor`, so it is classified by this same code. That is what
/// guarantees a descriptor added here is automatically understood in `extra`
/// position too, rather than needing a second, drifting match.
///
/// `RayleighDamping`'s `alpha : Frequency` and `beta : Time` are required, and
/// read under the transitional bare rule (`accept_field_or_bare`): a legacy
/// bare number still reads as SI, a wrong dimension is refused.
fn classify_descriptor(val: &Value) -> Result<DampingKind, InputDecodeError> {
    let Value::StructureInstance(descriptor) = val else {
        return Ok(DampingKind::Absent);
    };
    Ok(match descriptor.type_name.as_str() {
        "RayleighDamping" => DampingKind::Rayleigh {
            alpha: required_field_or_bare(
                descriptor,
                "RayleighDamping",
                "alpha",
                &frequency_spec(),
            )?,
            beta: required_field_or_bare(descriptor, "RayleighDamping", "beta", &time_spec())?,
        },
        "NoDamping" => DampingKind::NoDamping,
        // Task #6878. A missing / `Value::Undef` `extra` recurses to `Absent`
        // through the guard above: the stdlib default
        // (`param extra : DampingDescriptor = NoDamping()`) means a value that
        // came through the author surface always supplies `NoDamping`, but the
        // trampoline must not ASSUME a well-formed value and invent a default
        // it never saw.
        "MaterialDamping" => DampingKind::Material {
            extra: Box::new(classify_descriptor(
                descriptor.fields.get("extra").unwrap_or(&Value::Undef),
            )?),
        },
        other => DampingKind::Unsupported(other.to_string()),
    })
}

/// The per-solve damping contributions [`run_modal_analysis`] applies, resolved
/// ONCE from the options and the material before any expensive work runs.
///
/// Two INDEPENDENT contributions, summed per mode:
///   `zeta_material` — the modal-strain-energy term, MODE-INDEPENDENT across the
///                     FLEXIBLE band on this path (see [`plan_modal_damping`]
///                     for why);
///   `(alpha, beta)` — the Rayleigh coefficients, mode-dependent through ω.
///
/// The plan carries COEFFICIENTS ONLY; it does not own the near-zero-ω floor.
/// `total_damping_ratio` does, and it floors BOTH contributions together — so
/// `zeta_material` being mode-independent is a statement about the flexible
/// band, NOT a licence to add it unguarded. Why the material half is floored
/// too is argued once, on that function's doc.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ModalDampingPlan {
    zeta_material: f64,
    alpha: f64,
    beta: f64,
}

/// Resolve the damping descriptor plus the material's loss factor into a
/// [`ModalDampingPlan`] (task #6878, PRD leaf β).
///
/// ## The B4 argument, structurally
///
/// For every PRE-EXISTING descriptor this returns `zeta_material == 0.0` and an
/// `(alpha, beta)` pair that is bit-for-bit what the pre-#6878 Rayleigh-only
/// read returned. The per-mode expression therefore reduces to exactly the landed
/// one, and `NoDamping` / `RayleighDamping` results are byte-identical. That is
/// a property of this table, not of a test — but it is also pinned by
/// `trampoline_composes_material_damping_additively_with_extra` and by the
/// author-surface `material_damping_leaves_nodamping_and_rayleigh_byte_identical`.
///
/// ## Why ζ_material is MODE-INDEPENDENT here
///
/// [`run_modal_analysis`] reads exactly ONE material (`value_inputs[0]`), which
/// is PRD §C5's degenerate case: the energy ratio collapses to 1 for any mode
/// shape whatsoever, giving ζ = η/2 exactly. The derivation is written out once,
/// author-facing, on `structure def MaterialDamping`
/// (`crates/reify-compiler/stdlib/modal_analysis.ri`) — including the
/// FLEXIBLE-band qualifier — and is not repeated here.
///
/// What IS owned here is the implementation choice: that identity is realized as
/// an algebraic short-circuit rather than by summing per-element SE_e. The sum
/// would add per-element work, re-derive element matrices outside
/// `assemble_modal_km`, produce the same number to fp rounding, and introduce
/// accumulation error into an assertion whose whole point is exactness. The
/// heterogeneous case — where the ratio is genuinely ≠ 1 and ζ genuinely varies
/// by mode — is a later leaf of the same PRD and is deliberately not implemented
/// here.
///
/// ## Returns diagnostics alongside the plan
///
/// Both the `Material { extra }` arm and the `Unsupported` arm can discover a
/// declared damping intent this trampoline cannot honour, and dropping either
/// silently would reintroduce INV-SF-3 — one level down from where #6875 closed
/// it, and one level up, respectively. Those warnings are returned here rather
/// than pushed to a shared buffer so this fn stays a pure function of its two
/// inputs — which is what lets it be hoisted above the mesh build and the cache
/// lookup without ordering hazards. [`run_modal_analysis`] merges them at a
/// single, deterministic point.
///
/// ## The conformance rejection lives HERE, not at the call site
///
/// `MaterialDamping` over a material carrying no usable η has no honest answer,
/// so this fn returns `Err(material_not_damped_outcome(…))` and the producer
/// short-circuits on it. Expressing the missing η AS the rejection is what makes
/// the silent-ζ = 0 reconstruction unrepresentable: there is no `unwrap_or(0.0)`
/// floor to fall through, and no second call site that has to replicate a guard
/// to keep this one correct. A future producer that starts calling this fn
/// inherits the rejection rather than having to remember it.
///
/// `clippy::result_large_err` is allowed for the same reason its sibling guard
/// [`extract_density_or_degenerate`] allows it, and deliberately by the same
/// mechanism so the two read alike: the `Err` carries a [`ComputeOutcome`] that
/// [`run_modal_analysis`] returns BY VALUE and consumes immediately (the whole
/// compute contract traffics in by-value `ComputeOutcome`), so boxing this
/// transient rejection would add an allocation on a path that is about to return
/// anyway, for no benefit — and would leave the file's two short-circuit guards
/// gratuitously different in shape.
#[allow(clippy::result_large_err)]
fn plan_modal_damping(
    options: &Value,
    material: &Value,
) -> Result<(ModalDampingPlan, Vec<Diagnostic>), ComputeOutcome> {
    const UNDAMPED: ModalDampingPlan = ModalDampingPlan {
        zeta_material: 0.0,
        alpha: 0.0,
        beta: 0.0,
    };
    let no_diagnostics = Vec::new();
    let damping = classify_damping(options).map_err(|err| err.into_failed(MODAL_ANALYSIS))?;
    Ok(match damping {
        DampingKind::Absent | DampingKind::NoDamping => (UNDAMPED, no_diagnostics),
        DampingKind::Rayleigh { alpha, beta } => (
            ModalDampingPlan {
                zeta_material: 0.0,
                alpha,
                beta,
            },
            no_diagnostics,
        ),
        // A TOP-LEVEL descriptor this trampoline does not implement. The plan is
        // the undamped triple exactly as before #6878 — but no longer SILENTLY
        // so. `run_mechanism_modal` has degraded loudly here since #6875
        // (`W_MechanismModalUnsupportedDamping`), and once the `extra` slot below
        // started warning for a nested unsupported descriptor, staying mute for
        // the top-level one made the FEA path inconsistent with both its sibling
        // producer and with itself. The numbers are unchanged; only the silence
        // is (INV-SF-3).
        //
        // Distinct code from `W_ModalDampingUnsupportedExtra`, and deliberately
        // NOT a prefix of it, so a `contains` assertion cannot conflate the two
        // altitudes.
        DampingKind::Unsupported(type_name) => (
            UNDAMPED,
            vec![Diagnostic::warning(format!(
                "W_ModalDampingUnsupportedDescriptor: ModalOptions.damping is a \
                 `{type_name}` descriptor, which the FEA `modal_analysis` \
                 trampoline does not implement. Every Mode.damping_ratio is \
                 reported as 0 for this solve and ModalResult.damping still echoes \
                 the `{type_name}` descriptor you supplied — the declared damping \
                 intent is NOT applied. Only `NoDamping()`, \
                 `RayleighDamping(alpha, beta)` (ζ = (α + β·ω²)/(2·ω)) and \
                 `MaterialDamping(extra)` (ζ = ½·(Σ_e η_e·SE_e)/(Σ_e SE_e) + \
                 ζ_extra) are honored on this path."
            ))],
        ),
        DampingKind::Material { extra } => {
            // THE conformance decision, made here and nowhere else: a material
            // with no usable η cannot answer the modal-strain-energy question
            // this descriptor asks, and `Err` is the only honest reply. Folding
            // `None` to 0.0 here would be precisely the silent ζ = 0 PRD §C6
            // forbids, reconstructed inside the fn built to prevent it.
            let Some(eta) =
                extract_loss_factor(material).map_err(|err| err.into_failed(MODAL_ANALYSIS))?
            else {
                return Err(material_not_damped_outcome(material_type_name(material)));
            };
            let mut diagnostics = Vec::new();
            let (alpha, beta) = match *extra {
                DampingKind::Rayleigh { alpha, beta } => (alpha, beta),
                DampingKind::Absent | DampingKind::NoDamping => (0.0, 0.0),
                // A descriptor we cannot honour in `extra` position. The MSE
                // half IS applied — a PARTIAL degrade, not a failure — so this
                // is a Warning rather than the Error
                // `E_ModalDampingMaterialNotDamped` uses. Without it the
                // trait-typed `extra` slot would silently drop a declared
                // additive intent: the INV-SF-3 shape #6875 was filed to
                // eliminate one level up, reintroduced one level down.
                //
                // A NESTED `MaterialDamping` warns identically rather than
                // recursing into a second η/2 term: additive composition of a
                // descriptor with itself is not a defined semantics (PRD §C5),
                // and silently doubling ζ would be a worse answer than
                // declining with a warning.
                //
                // Message shape deliberately follows
                // `W_MechanismModalUnsupportedDamping` — same "the declared
                // intent is NOT applied" honesty framing — so the two damping
                // degrades read as one family.
                ref unhonored => {
                    let type_name = match unhonored {
                        DampingKind::Unsupported(name) => name.clone(),
                        DampingKind::Material { .. } => "MaterialDamping".to_string(),
                        // Unreachable: the two arms above cover every other
                        // variant. Named rather than `unreachable!()` so a future
                        // variant degrades loudly instead of panicking a solve.
                        other => format!("{other:?}"),
                    };
                    diagnostics.push(Diagnostic::warning(format!(
                        "W_ModalDampingUnsupportedExtra: MaterialDamping.extra is a \
                         `{type_name}` descriptor, which this trampoline does not \
                         implement as an additive companion. The modal-strain-energy \
                         half IS applied (ζ_i = ½·(Σ_e η_e·SE_e)/(Σ_e SE_e), which \
                         for this single-material model is η/2), but the `extra` half \
                         contributes 0 — the declared additive total is NOT what you \
                         get. Only `RayleighDamping(alpha, beta)` (ζ = (α + β·ω²)/(2·ω)) \
                         and `NoDamping()` are honored in `extra` position; \
                         `NoDamping()` is the default and means \"no additive \
                         companion\". Note that nesting `MaterialDamping` inside \
                         `extra` is not a defined composition — a descriptor cannot \
                         compose additively with itself."
                    )));
                    (0.0, 0.0)
                }
            };
            (
                ModalDampingPlan {
                    zeta_material: eta / 2.0,
                    alpha,
                    beta,
                },
                diagnostics,
            )
        }
    })
}

/// Extract the requested finite-element order from a `ModalOptions`
/// StructureInstance's `element_order` field.
///
/// An `ElementOrder.P2` enum value (runtime `Value::Enum { variant: "P2", .. }`)
/// selects [`ElementOrder::P2`] — the quadratic 10-node-tet path that resolves
/// bending curvature (task 4066). Everything else — a missing field, a non-enum
/// value, or the explicit `ElementOrder.P1` — defaults to [`ElementOrder::P1`],
/// keeping the constant-strain path and every existing P1 fixture/test bit-for-bit
/// unchanged (matching `ModalOptions.element_order`'s declared `ElementOrder.P1`
/// default). Mirrors [`extract_eigen_knobs`]'s match-then-default field reads;
/// the enum is discriminated solely by its `variant` tag, the runtime
/// representation of an `ElementOrder` value (reify-ir `Value::Enum`).
fn extract_element_order(val: &Value) -> ElementOrder {
    if let Value::StructureInstance(data) = val
        && let Some(Value::Enum { variant, .. }) = data.fields.get("element_order")
        && variant == "P2"
    {
        return ElementOrder::P2;
    }
    ElementOrder::P1
}

/// Build the homogeneous Dirichlet BCs from the `boundary_conditions` supports.
///
/// Realization is **per named face and KIND-AWARE** (task 6663): EVERY support
/// contributes constraints on its own target face, and what it constrains there
/// is decided by the support's `type_name` (via [`face_realization`]), not by how
/// many supports the model happens to carry.
///
///   • **`FixedSupport` (and every other support kind)** — clamp all three
///     translational DOFs on every mesh node of the named face
///     (`"x_min"`/`"x_max"`/`"y_min"`/`"y_max"`/`"z_min"`/`"z_max"`). This is the
///     cantilever root clamp (step-16), and — with BOTH end faces named — the
///     genuine clamped-clamped beam.
///
///   • **`PinnedSupport`** — a simple support: pin the transverse (Z) DOF on
///     every node of the named face plus the lateral (Y) DOF at the face's
///     neutral-axis node, leaving both bending rotations free (see
///     [`FaceRealization::PinTransverse`]) — but ONLY on a beam-axis end face of
///     a model whose supports name another distinct recognized face. A lone or
///     non-beam-axis pinned face clamps instead, matching
///     `PinnedOnTetEquivalentToFixed`; see [`face_realization`] for why that
///     scoping is load-bearing.
///
///   • **Simply-supported (pin-pin) special case** — when BOTH beam-axis end
///     faces (`"x_min"` AND `"x_max"`) are named AND every support naming an end
///     face is `PinnedSupport`, both end faces are simple supports and nothing
///     else restrains the beam axially, so ONE axial anchor is added
///     ([`pin_pin_axial_anchor`]). It re-interprets nothing: every face,
///     including the two ends, is realized per-face exactly as in any other
///     configuration.
///
/// **Why the kind matters here, even though a face-pin equals a face-clamp on a
/// solid tet body** (`reify-solver-elastic/src/shell_boundary.rs:133-140`,
/// `(Tet, Pinned) => (3, 3, PinnedOnTetEquivalentToFixed)`): that equivalence is
/// about a *single* face's DOF count in the static path. Two fully-clamped END
/// FACES are a genuinely different STRUCTURE from two pinned ones — the
/// clamped-clamped fundamental is `(4.730041/π)² = 2.267×` the simply-supported
/// one. Until task 6663 this function discriminated on the target face NAMES
/// only and threw the kind away, so two `FixedSupport`s silently produced the
/// bit-identical pinned-pinned BC set (measured: 391.049 Hz for both, against
/// the clamped-clamped analytic 900.7 Hz).
///
/// Takes only the node coordinates (`&[[f64; 3]]`) of the discretization the
/// trampoline hands to [`solve_modal_core`] — BC selection is coordinate-only and
/// never touches element connectivity, so the node slice is the whole contract
/// (no half-populated `BeamMesh` sentinel needed for the P2 path). The DOF indices
/// line up with the solve's mesh because both index the same node set.
/// `length`/`width`/`height` still parameterize the face-coordinate thresholds.
///
/// The returned vector is **sorted by `dof` and deduplicated**. A corner node
/// shared by two named faces is visited once per face, so the raw union repeats
/// that node's DOFs. That is harmless for the modal solve itself
/// (`solve_modal_core` records constraints idempotently via `is_constrained`),
/// but the same shape debug-PANICS in `apply_dirichlet_row_elimination`
/// (`reify-solver-elastic/src/boundary/dirichlet.rs:175-188`, "duplicate
/// DirichletBc dof"), so the uniqueness is part of this function's contract
/// rather than a downstream consumer's problem. Every BC here is homogeneous
/// (`value: 0.0`), so deduplicating by `dof` alone loses nothing.
///
/// # Diagnostics
///
/// Returns a [`DirichletRealization`], not a bare vector, because the
/// `PinnedSupport` realization decision depends on whether the model's
/// supports name ANOTHER DISTINCT RECOGNIZED face, and would otherwise be
/// invisible: naming or un-naming a second face elsewhere on the body
/// silently re-realizes a pinned beam end (clamp ⇄ simple support), and the
/// author's only observable would be a frequency that moved. Every such face
/// therefore carries one `I_ModalPinnedFaceRealization` `Severity::Info`
/// diagnostic naming what it was realized as AND why — see
/// [`pinned_end_face_realization_diagnostics`]. Numbers are unaffected; this
/// is a reporting channel only.
fn build_dirichlet_bcs(
    options: &Value,
    nodes: &[[f64; 3]],
    length: f64,
    width: f64,
    height: f64,
) -> DirichletRealization {
    let targets = support_targets(options);
    // Each target's realization is decided from its own [`FaceCompany`] — a
    // face-LOCAL fact, not a model-wide count. Two hazards fall out of that one
    // choice, and both are mechanism classes:
    //
    //   * A support whose target names NO recognized face constrains nothing
    //     (`per_face_bcs` skips it through this same [`face_bound`] predicate),
    //     so it must not give another face company — otherwise a typo'd name,
    //     or a support carrying no target at all, flips a
    //     `PinnedSupport` on a beam end from a clamp to a lone simple support,
    //     turning a well-posed cantilever into a mechanism. Pinned by
    //     `build_dirichlet_bcs_ignores_supports_that_name_no_face`.
    //   * DUPLICATES collapse. `[Pinned("x_min"), Pinned("x_min")]` — the
    //     ordinary copy-paste authoring error — names ONE face twice, and a
    //     face cannot be its own company, so it stays `Alone`, restoring the
    //     pre-6663 cantilever instead of flipping to a lone simple support —
    //     a mechanism, reported under a mere `W_ModalRigidBodyMode` Warning.
    //     Pinned by
    //     `build_dirichlet_bcs_ignores_duplicate_face_targets`.
    //
    // `PinTransverse` can fire ONLY when a beam-axis end face has another
    // DISTINCT face's company — and every such configuration is well posed:
    // the pin-pin special case below (both ends simple supports, one axial
    // anchor added), a propped cantilever (the other end `Fixed`, hence fully
    // clamped), or an end pin plus a non-end face, which always clamps (see
    // [`face_realization`]). So this closes the transverse-pin mechanism class
    // outright rather than documenting it as a residual.
    // `solve_generalized_eigen`'s singular-K fallback remains the backstop for
    // a singular K_free arriving by any other route.
    //
    // All three shapes are pinned by tests, so the argument cannot rot silently:
    // the pin-pin case and the propped cantilever by
    // `build_dirichlet_bcs_discriminates_support_kind` (i)/(iv), and the third —
    // where the whole argument rests on the non-end face being a FULL clamp — by
    // `build_dirichlet_bcs_pins_transversely_only_on_a_supported_beam_end` (iii).
    //
    // A face's company is still something the author did not write on the
    // support, which is why every pinned end face also reports what it was
    // realized as: see [`pinned_end_face_realization_diagnostics`].

    // Resolve every support's `FaceCompany` up front — ONCE per target — so
    // the per-face realization below and the diagnostics after it read the
    // exact same fact instead of each deriving their own; see
    // `pinned_end_face_realization_diagnostics`'s "One pass, two consumers".
    let companies: Vec<FaceCompany> = targets
        .iter()
        .map(|(_, target)| face_company(target, &targets))
        .collect();
    let faces: Vec<(FaceRealization, &str)> = targets
        .iter()
        .zip(companies.iter())
        .map(|((kind, target), company)| {
            (face_realization(*kind, target, company), target.as_str())
        })
        .collect();

    // Simply-supported (pin-pin) special case: BOTH beam-axis end faces named,
    // and every support naming an end face is Pinned. A single `FixedSupport`
    // among them makes this a clamped or propped configuration instead. Each
    // pinned end has the other as company, so both are already `PinTransverse`
    // simple supports; the special case only adds the axial anchor.
    let names_face = |face: &str| targets.iter().any(|(_, t)| t == face);
    let end_face_supports_all_pinned = targets
        .iter()
        .filter(|(_, t)| is_beam_axis_end_face(t))
        .all(|(kind, _)| *kind == DeclaredSupport::Pinned);
    let simply_supported =
        names_face("x_min") && names_face("x_max") && end_face_supports_all_pinned;
    let diagnostics =
        pinned_end_face_realization_diagnostics(&targets, &companies, simply_supported);

    let mut bcs = per_face_bcs(&faces, nodes, length, width, height);
    if simply_supported {
        bcs.push(pin_pin_axial_anchor(nodes, height));
    }
    DirichletRealization {
        bcs: normalize_bcs(bcs),
        diagnostics,
    }
}

/// What [`build_dirichlet_bcs`] realized: the Dirichlet set itself, plus the
/// advisory diagnostics explaining any realization the author cannot read off
/// their own declaration.
///
/// A struct rather than a bare `Vec<DirichletBc>` because the `PinnedSupport`
/// realization is decided per-face via [`face_company`], so the two halves
/// must be produced from the SAME per-target [`FaceCompany`] vector:
/// [`build_dirichlet_bcs`] computes it once and shares it with
/// [`pinned_end_face_realization_diagnostics`], so the note cannot drift from
/// the DOFs that were actually emitted — a sibling function recomputing the
/// decision from scratch is precisely the silent-BC-reinterpretation class
/// task 6663 exists to close.
struct DirichletRealization {
    /// The homogeneous Dirichlet set: sorted by `dof` and deduplicated.
    bcs: Vec<DirichletBc>,
    /// `Severity::Info` notes about context-dependent realizations. Empty for
    /// every model whose supports are all `FixedSupport`, and for every
    /// `PinnedSupport` that names no beam-axis end face — those realizations are
    /// unconditional and need no explanation.
    diagnostics: Vec<Diagnostic>,
}

/// What a `PinnedSupport` on a beam-axis end face is realized as whenever it is
/// not clamped ([`FaceRealization::PinTransverse`]), in the words every
/// `I_ModalPinnedFaceRealization` note uses — spelled once so the three notes
/// cannot drift apart from each other or from the realized DOFs.
const PINNED_BEAM_END_REALIZATION: &str = "a transverse (Z) pin across the face plus a lateral \
     (Y) anchor at its neutral-axis node — the simply-supported beam idealization, both bending \
     rotations free";

/// One `I_ModalPinnedFaceRealization` `Severity::Info` diagnostic per DISTINCT
/// beam-axis end face carrying a `PinnedSupport`, naming what that face was
/// realized as and WHY.
///
/// # Why this exists
///
/// [`face_realization`] decides what a `PinnedSupport` on a beam end constrains
/// from whether the model's supports name another distinct recognized face,
/// i.e. from something the author did NOT write on that support. Going from
/// `[Pinned("x_min")]` to `[Pinned("x_min"), Fixed("y_min")]` re-realizes
/// x_min from a full 3-DOF clamp to a simple support (a transverse Z pin plus
/// a lateral Y anchor), and vice versa on removal — a change of idealization
/// on a face that was never edited.
/// Without a diagnostic the only observable is a frequency that moved, which
/// is the same silent-BC-reinterpretation failure mode this task closes,
/// merely narrowed from "the kind is ignored" to "the kind is read in a
/// context you cannot see".
///
/// The scoping argument in [`face_realization`] stands: no reachable
/// `PinTransverse` configuration is a mechanism. This does not change any
/// number; it puts the face-company-dependence in the same diagnostic stream
/// the rest of the modal solve reports through, so the flip is legible in
/// BOTH directions (pinned as a simple support, and pinned-therefore-clamped).
///
/// # One pass, two consumers
///
/// `companies` is the SAME per-target [`FaceCompany`] vector
/// [`build_dirichlet_bcs`] computed to decide the DOFs (`face_company` is
/// called once per target, there, not here), so the message below is read
/// off the exact fact that drove the realization rather than a second call
/// to `face_company` that could in principle disagree. `WithAnotherFace`'s
/// payload is also what lets the message name the specific other face
/// (review suggestion 4), instead of merely asserting that one exists.
///
/// # What is reported, and what is not
///
/// One note per distinct face, not per support: `[Pinned("x_min"),
/// Pinned("x_min")]` is one face (the same `face_bound` predicate the decision
/// itself reads, so the message can never disagree with the decision it
/// describes) and gets one note. `FixedSupport` is silent — it clamps
/// unconditionally, so there is nothing context-dependent to explain. A
/// `PinnedSupport` on a NON-end face is silent for the same reason (it always
/// clamps). A `PinnedSupport` whose target names no recognized face is silent
/// because it selects nothing at all.
fn pinned_end_face_realization_diagnostics(
    targets: &[(DeclaredSupport, String)],
    companies: &[FaceCompany],
    simply_supported: bool,
) -> Vec<Diagnostic> {
    let mut seen: BTreeSet<(usize, bool)> = BTreeSet::new();
    let mut out = Vec::new();
    for ((kind, target), company) in targets.iter().zip(companies.iter()) {
        if *kind != DeclaredSupport::Pinned || !is_beam_axis_end_face(target) {
            continue;
        }
        let Some(bound) = face_bound(target) else {
            continue;
        };
        if !seen.insert(bound) {
            continue;
        }
        let message = if simply_supported {
            format!(
                "I_ModalPinnedFaceRealization: PinnedSupport on face \"{target}\" is realized as \
                 {PINNED_BEAM_END_REALIZATION}, because BOTH beam-axis end faces are pinned; \
                 ONE axial (X) anchor is added at the x_min neutral-axis node so K_free is not \
                 singular. The same declaration clamps all 3 translational DOFs when it is the \
                 only face the model's supports name."
            )
        } else if let FaceCompany::WithAnotherFace(other) = company {
            format!(
                "I_ModalPinnedFaceRealization: PinnedSupport on face \"{target}\" is realized as \
                 {PINNED_BEAM_END_REALIZATION}, because the model's supports also name \
                 \"{other}\". Were this the only face named, the SAME declaration would clamp \
                 all 3 translational DOFs instead and the fundamental would rise."
            )
        } else {
            format!(
                "I_ModalPinnedFaceRealization: PinnedSupport on face \"{target}\" clamps all 3 \
                 translational DOFs, because it is the only face the model's supports name (a \
                 lone simple support is a mechanism). Naming a second distinct face would \
                 re-realize this one as {PINNED_BEAM_END_REALIZATION}, and the fundamental \
                 would drop."
            )
        };
        out.push(Diagnostic::info(message));
    }
    out
}

/// Realize each `(what, face)` pair independently: select the face's nodes by
/// coordinate and emit that realization's DOFs.
///
/// Per-face and order-independent by construction, so a third support ADDS a
/// face rather than reinterpreting the whole model. (The pre-6663 discriminator
/// did the opposite: a set like `[x_min, x_max, y_min]` silently DROPPED y_min
/// and flipped the whole model to pin-pin, with no diagnostic. A target outside
/// the six recognized face names still selects nothing — that gap is unchanged
/// here — but it can no longer cause the rest of the model to be reinterpreted,
/// nor, since it no longer counts as a support upstream, another face's
/// realization to be flipped.)
///
/// # Scope of that claim
///
/// It is about THIS function: given `(realization, face)` pairs, each pair is
/// selected and emitted independently of the others. It is NOT a whole-pipeline
/// claim, because the upstream realization DECISION is still context-dependent:
/// [`face_realization`] takes a [`FaceCompany`], so adding a support **that
/// names a second DISTINCT recognized face** can flip a `Pinned` beam-end face
/// from a clamp to a simple support (transverse pin plus lateral anchor)
/// without that face being mentioned again. That is a deliberate, documented
/// trade-off (see [`face_realization`]'s "Why `Pinned` is not a simple support,
/// always"), not an oversight — and, since review
/// suggestion 1, a REPORTED one: every pinned beam-end face carries an
/// `I_ModalPinnedFaceRealization` Info diagnostic naming which way it went and
/// why ([`pinned_end_face_realization_diagnostics`]), so the flip is legible
/// without re-reading this paragraph. It still means "adds rather than
/// reinterprets" holds for face SELECTION and DOF emission, not for
/// the choice of realization. Two inputs that used to perturb that decision no
/// longer can, because face identity runs over DISTINCT FACES via
/// [`face_bound`]: a support naming NO recognized face cannot give another
/// face company, and a support DUPLICATING a face already named adds no OTHER
/// face to be company for.
///
/// The result is a raw union: repeats are possible when two faces share a corner
/// node, so callers must pass it through [`normalize_bcs`].
fn per_face_bcs(
    faces: &[(FaceRealization, &str)],
    nodes: &[[f64; 3]],
    length: f64,
    width: f64,
    height: f64,
) -> Vec<DirichletBc> {
    let extent = [length, width, height];
    let zero_dof = |dof: usize| DirichletBc { dof, value: 0.0 };
    let mut bcs = Vec::new();
    for (realization, target) in faces {
        // Face-name vocabulary lives in ONE place ([`face_bound`]), shared with
        // `face_company` in `build_dirichlet_bcs`, so the set of names that can
        // select nodes and the set that can influence a realization cannot
        // drift apart. An unrecognized name selects nothing, exactly as the
        // former inline `_ => false` arm did.
        let Some((axis, is_max)) = face_bound(target) else {
            continue;
        };
        let on_face = face_nodes(nodes, axis, is_max, extent[axis]);
        match realization {
            // Clamp: all three translational DOFs on every node of the face.
            FaceRealization::ClampAllDofs => {
                bcs.extend(on_face.flat_map(|n| (0..3).map(move |a| zero_dof(3 * n + a))));
            }
            // Simple support: Z on every node of the face, plus Y at the face's
            // neutral-axis node. See `FaceRealization::PinTransverse` for why
            // that leaves both bending rotations free.
            FaceRealization::PinTransverse => {
                assert_eq!(
                    axis, 0,
                    "PinTransverse is a beam-END realization: `face_realization` yields it \
                     only for a beam-axis end face, got {target:?}",
                );
                bcs.extend(on_face.map(|n| zero_dof(3 * n + 2)));
                let x_face = if is_max { extent[axis] } else { 0.0 };
                bcs.push(zero_dof(
                    3 * end_face_neutral_axis_node(nodes, x_face, height) + 1,
                ));
            }
        }
    }
    bcs
}

/// The indices of the nodes on the face `(axis, is_max)` selects (see
/// [`face_bound`]): coordinate `axis` within `1e-9` of `0` for a min face, or
/// of `extent` for a max face.
fn face_nodes(
    nodes: &[[f64; 3]],
    axis: usize,
    is_max: bool,
    extent: f64,
) -> impl Iterator<Item = usize> + '_ {
    let eps = 1e-9_f64;
    nodes
        .iter()
        .enumerate()
        .filter(move |(_, coord)| {
            if is_max {
                coord[axis] >= extent - eps
            } else {
                coord[axis] <= eps
            }
        })
        .map(|(n, _)| n)
}

/// Sort a homogeneous Dirichlet set by `dof` and drop repeats.
///
/// Required by `apply_dirichlet_row_elimination`'s debug assertion
/// (`reify-solver-elastic/src/boundary/dirichlet.rs:175-188`), which panics on a
/// duplicate `dof`, even though `solve_modal_core`'s own `is_constrained` map is
/// idempotent. Every BC [`build_dirichlet_bcs`] emits carries `value: 0.0`, so
/// collapsing by `dof` alone can never discard a distinct prescribed value.
fn normalize_bcs(mut bcs: Vec<DirichletBc>) -> Vec<DirichletBc> {
    bcs.sort_by_key(|b| b.dof);
    bcs.dedup_by_key(|b| b.dof);
    bcs
}

/// The node every beam-end anchor sits on: the one nearest `(x, 0, h/2)` —
/// on the end face at `x`, on the `y = 0` edge, at mid-height, the vertical
/// bending neutral axis. The single placement rule for the lateral anchor of
/// [`FaceRealization::PinTransverse`] and for [`pin_pin_axial_anchor`].
fn end_face_neutral_axis_node(nodes: &[[f64; 3]], x: f64, height: f64) -> usize {
    nearest_node(nodes, [x, 0.0, height / 2.0])
}

/// The pin-pin special case's ONE extra constraint: the axial (X) DOF at the
/// `x_min` face's neutral-axis node.
///
/// With both beam-axis end faces realized as simple supports
/// ([`FaceRealization::PinTransverse`]), axial translation is the ONLY
/// rigid-body mode left. The two faces' Z pins remove the Z translation, the
/// X-axis twist and the rigid Y-rotation; their two Y anchors, separated by
/// `L` along x, remove the Y translation and the rigid Z-rotation (one anchor
/// alone could not — a rotation about the vertical axis through it leaves it
/// fixed). Nothing restrains X, so without this anchor `K_free` is singular
/// and the shift-invert Cholesky fails. It sits on the neutral axis, where
/// vertical bending's `u = −(z − h/2)·dw/dx` vanishes, so it leaves the
/// support rotation free.
fn pin_pin_axial_anchor(nodes: &[[f64; 3]], height: f64) -> DirichletBc {
    DirichletBc {
        dof: 3 * end_face_neutral_axis_node(nodes, 0.0, height),
        value: 0.0,
    }
}

/// Index of the mesh node nearest `target` in Euclidean distance.
///
/// Used by [`end_face_neutral_axis_node`] to place the beam-end anchors
/// robustly — by coordinate, independent of `build_beam_mesh`'s internal node
/// numbering (mirroring the unit tests' coordinate-based face selection).
///
/// Fail-closed, never panics (PRD `compute-fea-hardening.md` Resolved design
/// decision 5): normalizes a non-finite squared distance to `+INFINITY` so a
/// non-finite node/target coordinate can never win an [`f64::total_cmp`]
/// pick, and emits a WARN as telemetry. Assumes coordinates stay within a
/// non-overflowing range — an extreme but finite coordinate that overflows
/// `dist2` to `+INFINITY` trips the same guard/WARN. See the tests below for
/// the NaN-sign-bit and infinite-coordinate edge cases this covers.
fn nearest_node(nodes: &[[f64; 3]], target: [f64; 3]) -> usize {
    let dist2 = |p: &[f64; 3]| -> f64 {
        let dx = p[0] - target[0];
        let dy = p[1] - target[1];
        let dz = p[2] - target[2];
        dx * dx + dy * dy + dz * dz
    };

    // Latches on any non-finite dist2 (NaN, or +INFINITY from a non-finite
    // or overflowing coordinate) for the WARN below, and normalizes NaN to
    // +INFINITY so it can never win the total_cmp pick (see doc comment).
    let saw_non_finite = std::cell::Cell::new(false);
    let key = |p: &[f64; 3]| -> f64 {
        let d = dist2(p);
        if !d.is_finite() {
            saw_non_finite.set(true);
        }
        if d.is_nan() { f64::INFINITY } else { d }
    };

    // Precompute each node's key once, rather than inside the `min_by`
    // comparator (which would otherwise re-run it ~2(n-1) times over the
    // node set for a single pick).
    let nearest = nodes
        .iter()
        .enumerate()
        .map(|(i, p)| (i, key(p)))
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(i, _)| i)
        .expect("beam mesh has at least one node");

    if saw_non_finite.get() {
        tracing::warn!(
            target: "reify_eval::modal_ops",
            reason = "non_finite_squared_distance",
            n_nodes = nodes.len(),
            "nearest_node: non-finite squared distance (non-finite or \
             overflowing node/target coordinate); falling back to total_cmp \
             for a deterministic nearest-node pick (a simply-supported BC \
             anchor may be mis-placed)"
        );
    }

    nearest
}

/// The support kind as **declared in the DSL**, read off
/// `StructureInstance.type_name` by [`support_targets`].
///
/// `FixedSupport` and `PinnedSupport` are declared with IDENTICAL field shapes
/// (`param target : Selector`, crates/reify-compiler/stdlib/fea_multi_case.ri),
/// so the `target` field alone cannot tell them apart — the kind has to be read
/// off the instance's `type_name` (task 6663).
///
/// **Deliberately NOT named `SupportKind`.** `reify_solver_elastic::SupportKind`
/// (re-exported from that crate's `lib.rs`, and this module already imports
/// several items from it) has the same two variant names but different
/// semantics: there, `Pinned` on a tet body IS a 3-DOF clamp
/// (`shell_boundary.rs`, `(Tet, Pinned) => (3, 3, PinnedOnTetEquivalentToFixed)`).
/// Here the variant records only what the author WROTE; what it constrains is
/// [`FaceRealization`], decided by [`face_realization`]. Keeping the two names
/// distinct stops a future reader from folding this enum into the existing
/// `use reify_solver_elastic::{…}` list and silently changing the meaning.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DeclaredSupport {
    /// `FixedSupport` (and every unrecognized support type name).
    Fixed,
    /// `PinnedSupport`.
    Pinned,
}

/// What a support actually constrains on its target face, after
/// [`face_realization`] has interpreted the declared kind in context.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FaceRealization {
    /// Clamp all three translational DOFs on every node of the face. This is
    /// also how a *pinned* face is realized everywhere else in the system
    /// (`PinnedOnTetEquivalentToFixed`), so it is the default, not the exception.
    ClampAllDofs,
    /// A simple support on a beam-axis end face: pin the transverse (Z) DOF on
    /// every node of the face, plus the lateral (Y) DOF at ONE node, the
    /// face's neutral-axis node ([`end_face_neutral_axis_node`]). The
    /// simply-supported BEAM idealization — see [`face_realization`] for why it
    /// is scoped rather than applied to every `PinnedSupport`.
    ///
    /// Both bending rotations stay free. `dw/dx` at the support is carried by
    /// the axial `u(z) = −(z − h/2)·dw/dx`, not by `w`, so pinning `w` across
    /// the face leaves it free; `dv/dx` is likewise carried by `u`, and a Y
    /// anchor at a single node leaves the rotation about the vertical axis
    /// through it free. The anchor sits at `z = h/2`, where vertical bending's
    /// Poisson lateral displacement `v = ν(z − h/2)κ(y − b/2)` vanishes, so it
    /// does not load the vertical modes.
    ///
    /// The anchor is a lateral SUPPORT, not only rigid-body removal: an end
    /// pinned in Z alone is laterally FREE, which would leave
    /// `[Fixed("x_min"), Pinned("x_max")]` a lateral clamped-free cantilever
    /// whose first Y-bending mode sits `(3.9266 / 1.8751)² ≈ 4.4×` below the
    /// propped bending fundamental.
    PinTransverse,
}

/// The two beam-axis end faces. The simply-supported idealization is about
/// these and only these: a "pin" on any other face is not a beam end support.
fn is_beam_axis_end_face(target: &str) -> bool {
    target == "x_min" || target == "x_max"
}

/// Which coordinate bound a target face name selects: the axis index
/// (`0 = x`, `1 = y`, `2 = z`) and whether it is the MAX end of that axis'
/// extent. `None` for any name outside the six recognized faces.
///
/// This is the SINGLE place the face-name vocabulary is written down. Two
/// callers depend on it agreeing with itself:
///   * [`per_face_bcs`] selects a face's nodes through it, and
///   * [`face_company`] compares faces' bounds through it to decide whether a
///     `PinnedSupport` on a beam end realizes as a simple support or a clamp.
///
/// Keeping both on one predicate is what stops a support that can select NO
/// node from silently changing another face's realization: before task 6663's
/// amendment the decision read `targets.len()`, so `[Pinned("x_min"),
/// Fixed("<typo>")]` — or a support naming the empty face — counted as two
/// supports and flipped `x_min` from a clamp
/// (a well-posed cantilever) to a Z-only pin (a 4-rigid-body-mode mechanism).
///
/// The `(axis, is_max)` return is also what makes face identity independent of
/// spelling: identifying a face by the bound it selects, rather than by its
/// target string, is what makes `[Pinned("x_min"), Pinned("x_min")]`'s second
/// entry resolve to the SAME face as the first rather than another one, so
/// [`face_company`] reports it `Alone` rather than in company.
fn face_bound(target: &str) -> Option<(usize, bool)> {
    match target {
        "x_min" => Some((0, false)),
        "x_max" => Some((0, true)),
        "y_min" => Some((1, false)),
        "y_max" => Some((1, true)),
        "z_min" => Some((2, false)),
        "z_max" => Some((2, true)),
        _ => None,
    }
}

/// Whether the model's supports name a recognized face OTHER than `target`'s
/// own — the face-LOCAL fact [`face_realization`] decides a `PinnedSupport`
/// beam end's transverse-pin eligibility from, in place of a model-wide count.
///
/// Not `Copy` (review suggestion 4): `WithAnotherFace` carries the OTHER
/// face's target name, so [`pinned_end_face_realization_diagnostics`] can
/// name it in the note instead of only asserting that it exists.
#[derive(Clone, PartialEq, Eq, Debug)]
enum FaceCompany {
    /// No support names a recognized face other than this one's own.
    Alone,
    /// At least one support names a DISTINCT recognized face — this is its
    /// target string, as declared (the first one found, when there are
    /// several).
    WithAnotherFace(String),
}

/// Decide `target`'s [`FaceCompany`]: whether `targets` names a recognized
/// face other than `target`'s own, identified by [`face_bound`] rather than by
/// spelling.
///
/// # Precondition
///
/// `target` is expected to be the target of one of the entries in `targets` —
/// both call sites ask this only of a face that is itself one of the model's
/// declared support targets ([`build_dirichlet_bcs`] maps over `targets`
/// itself to build `companies`, and
/// [`pinned_end_face_realization_diagnostics`] receives that same vector
/// zipped with `targets`). The function still returns for a `target` outside
/// that list, but nothing relies on that answer meaning anything — see
/// `face_company_identifies_faces_by_bound` for the cases that matter.
///
/// The KIND each support declared is deliberately not read here — company is
/// about which faces are RECOGNIZED, not about what any of them constrain;
/// [`face_realization`] is what reads the kind. Identifying a face by the
/// coordinate bound [`face_bound`] resolves it to, rather than by its target
/// string, is what makes a duplicate spelling of `target` not count as
/// "another face" (it resolves to the same bound as `target`'s own) and an
/// unrecognized or empty target no face at all (`face_bound` returns `None`,
/// which cannot equal anything).
fn face_company(target: &str, targets: &[(DeclaredSupport, String)]) -> FaceCompany {
    let own = face_bound(target);
    match targets
        .iter()
        .find(|(_, t)| face_bound(t).is_some_and(|b| Some(b) != own))
    {
        Some((_, other)) => FaceCompany::WithAnotherFace(other.clone()),
        None => FaceCompany::Alone,
    }
}

/// Decide what `kind` constrains on `target`, given whether the model's
/// supports name another DISTINCT RECOGNIZED face (`company` — see
/// [`face_company`], which reads [`face_bound`]; a support that can select no
/// node contributes no face, and a support naming the SAME face as `target`
/// gives it no OTHER face's company, because neither may flip `target`'s own
/// realization).
///
/// `Fixed` always clamps. `Pinned` realizes as a simple support
/// ([`FaceRealization::PinTransverse`]: a transverse pin plus a lateral anchor)
/// ONLY on a beam-axis end face that has another DISTINCT face's company;
/// otherwise it clamps like every other pinned face in the system.
///
/// Because that decision reads a fact the author did not write on the
/// support, [`build_dirichlet_bcs`] reports it: every pinned beam-end face
/// gets an `I_ModalPinnedFaceRealization` Info diagnostic in BOTH directions
/// (see [`pinned_end_face_realization_diagnostics`]). The rules below decide
/// the realization; that diagnostic is what makes the decision legible.
///
/// # Why `Pinned` is not a simple support, always
///
/// The simple-support realization is a property of the simply-supported BEAM
/// idealization, not of the `PinnedSupport` kind. Everywhere else in the system
/// a pin on a solid tet body is a full 3-DOF clamp
/// (`reify-solver-elastic/src/shell_boundary.rs`,
/// `(Tet, Pinned) => (3, 3, PinnedOnTetEquivalentToFixed)`; the static path's
/// `loads_supports_to_bc_node_sets` clamps all three DOFs for any support kind).
/// Applying it per face unconditionally would make the same DSL word mean
/// two different things in two solvers, and would regress two configurations
/// that used to return a real answer into ≈ 0 Hz mechanisms reported under a
/// mere Warning:
///
///   * `[PinnedSupport on x_min]` alone — a LONE support is the model's only
///     restraint, and a lone simple support is a mechanism by construction:
///     nothing restrains the X translation, the hinge rotation about the
///     face's own Y axis, or the rotation about the vertical axis through its
///     single lateral anchor. Pre-6663 this returned the cantilever answer,
///     which is also what
///     `PinnedOnTetEquivalentToFixed` says a single pinned tet face means.
///     Clamping restores that.
///   * `[PinnedSupport on y_min, PinnedSupport on y_max]` — neither face is a
///     beam end, so Z-pinning both leaves the beam free to slide axially.
///
/// Both propped configurations the task cares about are unaffected: the
/// pin-pin special case in [`build_dirichlet_bcs`] handles two pinned end
/// faces, and `[Fixed("x_min"), Pinned("x_max")]` still realizes x_max as a
/// genuine simple-support prop (two distinct faces, beam-axis end face).
///
/// # Why company is about FACES and not about supports
///
/// A duplicated support — `[Pinned("x_min"), Pinned("x_min")]`, the ordinary
/// copy-paste authoring error — names one face twice. Reading SUPPORTS as
/// company made that a two-support model and flipped x_min to `PinTransverse`,
/// i.e. turned a well-posed cantilever into a 4-rigid-body-mode mechanism
/// whose ≈ 0 Hz modes come back under a mere `W_ModalRigidBodyMode` Warning.
/// Reading distinct FACES as company makes the duplicate `Alone` again (the
/// pre-6663 clamp) and, as [`build_dirichlet_bcs`] argues in its own comment,
/// leaves NO reachable `PinTransverse` configuration that is a mechanism: a
/// second distinct face is either the other beam end (pin-pin special case, or
/// `Fixed` and therefore clamped) or a non-end face, which always clamps.
fn face_realization(kind: DeclaredSupport, target: &str, company: &FaceCompany) -> FaceRealization {
    match kind {
        DeclaredSupport::Fixed => FaceRealization::ClampAllDofs,
        DeclaredSupport::Pinned
            if is_beam_axis_end_face(target)
                && matches!(company, FaceCompany::WithAnotherFace(_)) =>
        {
            FaceRealization::PinTransverse
        }
        DeclaredSupport::Pinned => FaceRealization::ClampAllDofs,
    }
}

/// Collect the `(declared kind, target face name)` pairs from the options'
/// `boundary_conditions` list. The face name is the `Named` leaf of the typed
/// `target` selector (`face(beam, "x_min")` → `"x_min"`), read by
/// [`decode_target`]. Non-StructureInstance entries and entries without a
/// target are skipped. An entry whose target is not a Named-leaf selector — a
/// predicate or composed selector the kind-agnostic `Selector` field admits
/// (`faces(beam)`, a union), or a bare `Value::String` (D8) — is skipped with a
/// `tracing::warn!`, as `parse_pressure_spec` does for a dropped pressure load,
/// because the solve then runs without that support. Interim name read;
/// Bmig2-consume (#5313, PRD D9) replaces it with node-set resolution.
///
/// The kind is read off `StructureInstance.type_name`: `"PinnedSupport"` maps to
/// [`DeclaredSupport::Pinned`], and EVERY other type name to
/// [`DeclaredSupport::Fixed`].
/// Defaulting unknown names to `Fixed` is what keeps every pre-task-6663
/// configuration bit-for-bit identical except the two-`FixedSupport` one that was
/// the bug. Note that `RollerSupport`/`DisplacementSupport` are still name-
/// dispatched builtins returning a `Value::Map`, which this function already
/// skips because it requires a `Value::StructureInstance`.
fn support_targets(options: &Value) -> Vec<(DeclaredSupport, String)> {
    let mut targets = Vec::new();
    if let Value::StructureInstance(data) = options
        && let Some(Value::List(items)) = data.fields.get("boundary_conditions")
    {
        for item in items {
            let Value::StructureInstance(support) = item else {
                continue;
            };
            let Some(target_val) = support.fields.get("target") else {
                continue;
            };
            let Ok(Target::Named(target)) = decode_target(support, "Support", "target") else {
                tracing::warn!(
                    support = %support.type_name,
                    target = ?target_val,
                    "{}.target is not a single Named-leaf selector; the modal solve \
                     does not realize this support",
                    support.type_name,
                );
                continue;
            };
            let kind = if support.type_name == "PinnedSupport" {
                DeclaredSupport::Pinned
            } else {
                DeclaredSupport::Fixed
            };
            targets.push((kind, target));
        }
    }
    targets
}

/// Reshape a full-DOF mode shape `phi_full` (length `3·n_nodes`, `0.0` at
/// constrained DOFs) into the `List<Vector3<Dimensionless>>` representation
/// declared on `Mode.shape`: one per-node displacement `Vector([Real;3])` per
/// mesh node, collected into a `List`.
fn mode_shape_value(phi_full: &[f64]) -> Value {
    debug_assert_eq!(
        phi_full.len() % 3,
        0,
        "phi_full must have exactly 3 DOFs per node (got len={})",
        phi_full.len()
    );
    Value::List(
        phi_full
            .chunks_exact(3)
            .map(|c| {
                Value::Vector(vec![
                    Value::Real(c[0]),
                    Value::Real(c[1]),
                    Value::Real(c[2]),
                ])
            })
            .collect(),
    )
}

/// Fetch field `name` from a StructureInstance `val`, cloning it; returns
/// `fallback` if `val` is not a StructureInstance or lacks the field. Used to
/// echo the input `boundary_conditions` / `damping` onto the `ModalResult`.
fn field_or(val: &Value, name: &str, fallback: Value) -> Value {
    if let Value::StructureInstance(data) = val
        && let Some(v) = data.fields.get(name)
    {
        return v.clone();
    }
    fallback
}

#[cfg(test)]
mod tests {
    use faer::sparse::SparseRowMat;
    use reify_core::{Diagnostic, DimensionVector, Severity};
    use reify_ir::{PersistentMap, StructureInstanceData, StructureTypeId, Value};
    use reify_solver_elastic::assembly::test_support::promote_tets_to_p2;
    use reify_solver_elastic::{DirichletBc, EigenSolverOptions, IsotropicElastic};
    use reify_stdlib::dynamics::mass_props::resolve_density_strict;
    use reify_stdlib::modal::free_vibration::{
        frequency_hz_to_eigenvalue, is_rigid_body_mode, rayleigh_damping_ratio,
    };
    use reify_stdlib::modal::trampoline::{ModalCacheKey, TransientCacheKey};
    use reify_stdlib::modal::transient::uniform_time_grid;

    use std::collections::HashSet;

    use super::{
        BeamMesh, DENSE_FALLBACK_MAX_DIM, DampingKind, DeclaredSupport, FaceCompany,
        FaceRealization,
        ModalAnalysisCache, ModalAssembly,
        ModalCoreResult, ModalDampingPlan, ModalMesh, ModalTrampolineRun, TransientCache,
        assemble_mechanism_km,
        assemble_modal_km, build_beam_mesh, build_dirichlet_bcs, classify_damping,
        degenerate_displacement_history, degenerate_modal_result, displacement_at_trampoline,
        eigensolve_modal, extract_density_or_degenerate, extract_eigen_knobs,
        extract_loss_factor, extract_reference_direction, face_company, face_realization,
        frobenius_norm,
        modal_convergence_warning,
        mode_shape_value,
        nearest_node,
        placeholder_part, plan_modal_damping,
        resolve_location_node, rigid_body_mode_diagnostic, run_modal_analysis,
        run_transient_response,
        ModalSolveFault, shift_window_is_reportable,
        solve_generalized_eigen,
        solve_mechanism_modal_trampoline,
        solve_modal_analysis_trampoline, solve_modal_core, solve_transient_response_trampoline,
        support_targets,
    };
    use crate::{CancellationHandle, ComputeOutcome};
    /// The 1-D Laplacian pencil and its closed form come from the solver crate's
    /// `#[doc(hidden)] pub` test-support seam — the same seam this module already
    /// imports `promote_tets_to_p2` through — so the fixture and its formula have
    /// ONE definition across the four test sites that drive them.
    use reify_solver_elastic::eigensolve::test_support::{laplacian_lambda, laplacian_pencil};

    /// `aᵀ · M · b` for the free×free mass matrix `M` (sparse CSR row matvec then
    /// dot). Test-local invariant probe; the production normalization path
    /// computes the same generalized mass via its own helper in step 6.
    fn m_quadratic_form(m: &SparseRowMat<usize, f64>, a: &[f64], b: &[f64]) -> f64 {
        let sym = m.symbolic();
        let mut acc = 0.0_f64;
        for (r, &a_r) in a.iter().enumerate() {
            let cols = sym.col_idx_of_row_raw(r);
            let vals = m.val_of_row(r);
            let mut mb_r = 0.0_f64;
            for (col_raw, &v) in cols.iter().zip(vals.iter()) {
                mb_r += v * b[*col_raw];
            }
            acc += a_r * mb_r;
        }
        acc
    }

    /// Steel-like isotropic material (E = 205 GPa, ν = 0.29) shared across the
    /// modal core-solver fixtures.
    fn steel() -> IsotropicElastic {
        IsotropicElastic {
            youngs_modulus: 205e9,
            poisson_ratio: 0.29,
        }
    }

    /// Steel density (kg/m³) — feeds the consistent mass matrix.
    const STEEL_DENSITY: f64 = 7850.0;

    /// Build homogeneous Dirichlet BCs clamping every DOF on the x_min (root)
    /// face — the cantilever root clamp. Returns the BC list together with the
    /// constrained-DOF index list (for the zeroed-shape assertion).
    ///
    /// The face is identified by node coordinate (`x ≈ 0`) read from the shared
    /// [`build_beam_mesh`] mesh, so the test stays robust to the internal node
    /// numbering of `solve_modal_core` (which meshes via the same helper).
    fn clamp_x_min_face(nodes: &[[f64; 3]]) -> (Vec<DirichletBc>, Vec<usize>) {
        let mut bcs = Vec::new();
        let mut dofs = Vec::new();
        for (n, coord) in nodes.iter().enumerate() {
            if coord[0] <= 1e-9 {
                for axis in 0..3 {
                    bcs.push(DirichletBc {
                        dof: 3 * n + axis,
                        value: 0.0,
                    });
                    dofs.push(3 * n + axis);
                }
            }
        }
        (bcs, dofs)
    }

    /// step-3 (RED → GREEN in step-4): shape + sanity pin for `solve_modal_core`.
    ///
    /// Coarse root-clamped block fixture (X = length = 20 mm beam axis,
    /// Y = width = 50 mm, Z = height = 100 mm bending axis). The internal
    /// shear-locking-aware mesh yields nx=1, ny=1, nz=6 → 28 nodes, 42 free DOFs
    /// — small enough for the eigensolver's dense fallback (fast, deterministic).
    /// This is a structural pin, NOT an accuracy check (frequency accuracy is
    /// the e2e test's job, steps 15/17).
    #[test]
    fn solve_modal_core_returns_well_shaped_result_for_coarse_cantilever() {
        let length = 0.02_f64; // X — beam axis (short → coarse mesh)
        let width = 0.05_f64; // Y — width
        let height = 0.1_f64; // Z — bending axis

        let mesh = build_beam_mesh(length, width, height);
        let (bcs, constrained_dofs) = clamp_x_min_face(&mesh.nodes);
        assert!(
            !constrained_dofs.is_empty(),
            "fixture must clamp at least one face DOF",
        );

        let eigen_opts = EigenSolverOptions {
            n_modes: 3,
            tol: 1e-8,
            max_iters: 200,
            sigma: 0.0,
        };

        let result: ModalCoreResult = solve_modal_core(
            ModalMesh::P1(&mesh),
            STEEL_DENSITY,
            &steel(),
            [0.0, 0.0, 1.0], // reference_direction; unused by this assertion
            &bcs,
            &eigen_opts,
        );

        // (a) n_nodes matches the shared mesh; ≥ 1 mode returned.
        assert_eq!(
            result.n_nodes,
            mesh.nodes.len(),
            "result.n_nodes must equal the shared mesh node count",
        );
        assert!(
            !result.frequencies.is_empty(),
            "expect at least 1 mode; got {}",
            result.frequencies.len(),
        );

        // (b) frequencies finite, strictly positive, sorted ascending.
        for (i, &f) in result.frequencies.iter().enumerate() {
            assert!(
                f.is_finite() && f > 0.0,
                "frequency[{i}] = {f} must be finite and strictly positive",
            );
        }
        for w in result.frequencies.windows(2) {
            assert!(
                w[0] <= w[1],
                "frequencies must be sorted ascending: {} > {}",
                w[0],
                w[1],
            );
        }

        // (c) one full-DOF mode shape per frequency, each length 3·n_nodes.
        assert_eq!(
            result.phi_full.len(),
            result.frequencies.len(),
            "one full mode shape per returned frequency",
        );
        for (i, phi) in result.phi_full.iter().enumerate() {
            assert_eq!(
                phi.len(),
                3 * result.n_nodes,
                "mode {i} shape length must be 3·n_nodes = {}",
                3 * result.n_nodes,
            );
        }

        // (d) every constrained (Dirichlet) DOF is exactly 0.0 in every
        //     scattered mode shape (free-DOF subspace scatter-back).
        for (i, phi) in result.phi_full.iter().enumerate() {
            for &g in &constrained_dofs {
                assert_eq!(
                    phi[g], 0.0,
                    "mode {i}: constrained DOF {g} must be exactly 0.0",
                );
            }
        }
    }

    /// step-3 (RED → GREEN in step-4): the `assemble_modal_km` ↔
    /// `eigensolve_modal` split that lets the warm-state cache hold the
    /// BC-/n_modes-independent assembled `(K, M)`.
    ///
    /// `solve_modal_core` is split into a `assemble_modal_km` (the expensive
    /// per-element K/M assembly + the `‖K‖_F`/`‖M‖_F` norms — BC- and
    /// n_modes-independent) and a cheap `eigensolve_modal` (free-DOF projection +
    /// eigensolve). This pins both halves on the coarse cantilever fixture:
    ///
    /// (a) the `ModalAssembly`'s `n_nodes` and norms BIT-equal what a full
    ///     `solve_modal_core` reports for the same inputs — equal by construction
    ///     because step-4 MOVES the assembly + Frobenius-norm code unchanged.
    /// (b) ONE assembled `ModalAssembly` is reusable across requests that differ
    ///     only in `n_modes`: `eigensolve_modal` run with n_modes = 2 then 4 on
    ///     the SAME assembly returns 2 and 4 modes, and the fundamental is
    ///     bit-stable (both stay in the dense regime — `n_free = 42 ≤
    ///     max(64, 2·n_modes)` — so the lowest eigenpair of the fixed pencil is
    ///     identical regardless of the requested count). This is the cache's
    ///     reason for being: amortize the assembly across an `n_modes` sweep.
    ///
    /// RED: `assemble_modal_km` / `eigensolve_modal` / `ModalAssembly` do not
    /// exist until step-4.
    #[test]
    fn assemble_then_eigensolve_splits_core_and_reuses_assembly() {
        let length = 0.02_f64; // X — beam axis
        let width = 0.05_f64; // Y — width
        let height = 0.1_f64; // Z — bending axis

        let mesh = build_beam_mesh(length, width, height);
        let (bcs, _) = clamp_x_min_face(&mesh.nodes);
        let reference_direction = [0.0, 0.0, 1.0];

        // ── (a) assembly n_nodes / norms equal a full solve_modal_core's ──────
        let assembly: ModalAssembly =
            assemble_modal_km(ModalMesh::P1(&mesh), STEEL_DENSITY, &steel());
        let opts2 = EigenSolverOptions {
            n_modes: 2,
            tol: 1e-9,
            max_iters: 200,
            sigma: 0.0,
        };
        let core = solve_modal_core(
            ModalMesh::P1(&mesh),
            STEEL_DENSITY,
            &steel(),
            reference_direction,
            &bcs,
            &opts2,
        );
        assert_eq!(
            assembly.n_nodes, core.n_nodes,
            "assembly n_nodes must equal core n_nodes",
        );
        assert_eq!(
            assembly.mass_matrix_norm.to_bits(),
            core.mass_matrix_norm.to_bits(),
            "assembly ‖M‖_F must bit-equal core's (code moved unchanged)",
        );
        assert_eq!(
            assembly.stiffness_matrix_norm.to_bits(),
            core.stiffness_matrix_norm.to_bits(),
            "assembly ‖K‖_F must bit-equal core's (code moved unchanged)",
        );

        // ── (b) one assembly, two eigensolves differing only in n_modes ───────
        let r2: ModalCoreResult = eigensolve_modal(&assembly, reference_direction, &bcs, &opts2);
        let opts4 = EigenSolverOptions {
            n_modes: 4,
            tol: 1e-9,
            max_iters: 200,
            sigma: 0.0,
        };
        let r4: ModalCoreResult = eigensolve_modal(&assembly, reference_direction, &bcs, &opts4);
        assert_eq!(r2.frequencies.len(), 2, "n_modes = 2 must return 2 modes");
        assert_eq!(r4.frequencies.len(), 4, "n_modes = 4 must return 4 modes");

        // Fundamental is the lowest eigenpair of the SAME (K_free, M_free) pencil
        // in both runs → identical to a tight relative tolerance (the assembly
        // was reused, not rebuilt; both runs take the dense path).
        let (f2, f4) = (r2.frequencies[0], r4.frequencies[0]);
        assert!(
            f2 > 0.0 && f2.is_finite(),
            "fundamental must be finite/positive: {f2}"
        );
        let rel = (f2 - f4).abs() / f4.abs().max(1.0);
        assert!(
            rel < 1e-9,
            "fundamental must be invariant across n_modes on one reused assembly: \
             {f2} vs {f4} (rel {rel:e})",
        );
    }

    // ── task-κ cache-aware core (`run_modal_analysis`) fixtures ──────────────

    /// Build the 5 modal `value_inputs` (material, length, width, height,
    /// ModalOptions) the cache tests drive `run_modal_analysis` with. Geometry +
    /// `density` are the `(K,M)`-determining inputs; `n_modes` is excluded from
    /// the key; `element_order` (when `Some`) is the runtime enum value the
    /// trampoline maps to the key's discriminant. A single `x_min` clamp keeps
    /// `K_free` SPD (well-posed eigenproblem).
    fn modal_inputs(
        length: f64,
        width: f64,
        height: f64,
        density: f64,
        n_modes: i64,
        element_order: Option<Value>,
    ) -> Vec<Value> {
        let mut opts = vec![
            ("n_modes".to_string(), Value::Int(n_modes)),
            (
                "boundary_conditions".to_string(),
                Value::List(vec![fixed_support("x_min")]),
            ),
            (
                "reference_direction".to_string(),
                Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
            ),
        ];
        if let Some(eo) = element_order {
            opts.push(("element_order".to_string(), eo));
        }
        vec![
            material_with_density(Some(density)),
            length_scalar(length),
            length_scalar(width),
            length_scalar(height),
            modal_options(opts),
        ]
    }

    // ── S15 α T1/T2 (task 8674): free vibration decodes an ElasticMaterial ──

    fn run_free_vibration(material: Value) -> ComputeOutcome {
        let mut inputs = modal_inputs(0.5, 0.05, 0.05, 7850.0, 2, None);
        inputs[0] = material;
        solve_modal_analysis_trampoline(
            &inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        )
    }

    /// The presets carry a positive density, so the density guard passes and
    /// the material decode is what fails, with ONE coded Error naming the
    /// trait path.
    #[test]
    fn free_vibration_fails_a_malformed_elastic_material_naming_the_trait_path() {
        use crate::compute_targets::stdlib_inputs::test_support::{
            assert_one_coded_error, material_missing_poisson_ratio,
            material_with_length_youngs_modulus,
        };
        assert_one_coded_error(
            &run_free_vibration(material_missing_poisson_ratio()),
            reify_core::DiagnosticCode::ComputeInputMalformed,
            "ElasticMaterial.poisson_ratio",
        );
        assert_one_coded_error(
            &run_free_vibration(material_with_length_youngs_modulus()),
            reify_core::DiagnosticCode::DimensionedArgRejected,
            "ElasticMaterial.youngs_modulus",
        );
    }

    fn run_free_vibration_with_dim(index: usize, dim: Value) -> ComputeOutcome {
        let mut inputs = modal_inputs(0.5, 0.05, 0.05, 7850.0, 2, None);
        inputs[index] = dim;
        solve_modal_analysis_trampoline(
            &inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        )
    }

    /// The beam geometry reads through `length_spec`: a dimension other than
    /// Length is rejected, a bare number is malformed, and an unresolved one
    /// fails quietly. None of them is read as metres.
    #[test]
    fn free_vibration_reads_its_beam_geometry_as_lengths() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        for (index, arg) in [(1, "length"), (2, "width"), (3, "height")] {
            let mass = Value::Scalar {
                si_value: 0.05,
                dimension: DimensionVector::MASS,
            };
            let rejected = run_free_vibration_with_dim(index, mass);
            assert_one_coded_error(
                &rejected,
                reify_core::DiagnosticCode::DimensionedArgRejected,
                &format!("modal_analysis: {arg} argument expects Length"),
            );
            assert_one_coded_error(
                &run_free_vibration_with_dim(index, Value::Real(0.05)),
                reify_core::DiagnosticCode::ComputeInputMalformed,
                arg,
            );
            match run_free_vibration_with_dim(index, Value::Undef) {
                ComputeOutcome::Failed { diagnostics, .. } => {
                    assert!(diagnostics.is_empty(), "{arg}: {diagnostics:?}")
                }
                other => panic!("an Undef {arg} must fail quietly, got {other:?}"),
            }
        }
    }

    // ── S15 γ T8 (task 8683): free vibration decodes its supports ──

    fn run_free_vibration_with_supports(supports: Vec<Value>) -> ComputeOutcome {
        let mut inputs = modal_inputs(0.5, 0.05, 0.05, 7850.0, 2, None);
        inputs[4] = with_field(
            inputs[4].clone(),
            "boundary_conditions",
            Some(Value::List(supports)),
        );
        solve_modal_analysis_trampoline(
            &inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        )
    }

    /// A support kind the solver does not know is refused naming it and the
    /// trait, never realized as a clamp.
    #[test]
    fn free_vibration_fails_an_unknown_support_type_name_as_unknown_variant() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        let roller = struct_instance(
            "RollerSupport",
            vec![("target".to_string(), face_target("x_min"))],
        );
        assert_one_coded_error(
            &run_free_vibration_with_supports(vec![roller]),
            reify_core::DiagnosticCode::ComputeInputMalformed,
            "Support: unknown variant \"RollerSupport\"",
        );
    }

    /// A support with no target is refused naming its own field, never
    /// silently dropped.
    #[test]
    fn free_vibration_fails_a_support_without_a_target_as_missing() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        assert_one_coded_error(
            &run_free_vibration_with_supports(vec![struct_instance("FixedSupport", vec![])]),
            reify_core::DiagnosticCode::ComputeInputMalformed,
            "FixedSupport.target",
        );
    }

    /// An unresolved modulus fails quietly: Undef in, Undef out.
    #[test]
    fn free_vibration_fails_an_unresolved_youngs_modulus_quietly() {
        use crate::compute_targets::stdlib_inputs::test_support::{
            hand_built_material, steel_density,
        };
        let material = hand_built_material(vec![
            ("youngs_modulus", Value::Undef),
            ("poisson_ratio", Value::Real(0.29)),
            ("density", steel_density()),
        ]);
        match run_free_vibration(material) {
            ComputeOutcome::Failed {
                diagnostics,
                structured_detail,
            } => {
                assert!(diagnostics.is_empty(), "{diagnostics:?}");
                assert!(structured_detail.is_empty());
            }
            other => panic!("an Undef youngs_modulus must fail quietly, got {other:?}"),
        }
    }

    /// Number of `Mode`s in a `Completed` `ModalResult` outcome (panics if the
    /// outcome is not a well-shaped Completed ModalResult).
    fn modes_len(outcome: &ComputeOutcome) -> usize {
        let ComputeOutcome::Completed { result, .. } = outcome else {
            panic!("expected a Completed outcome, got {outcome:?}");
        };
        let Value::StructureInstance(data) = result else {
            panic!("expected a ModalResult StructureInstance, got {result:?}");
        };
        match data.fields.get("modes") {
            Some(Value::List(m)) => m.len(),
            other => panic!("ModalResult.modes must be a List; got {other:?}"),
        }
    }

    /// step-5 (RED → GREEN in step-6): the cache-aware core `run_modal_analysis`
    /// donates a `ModalAnalysisCache` warm state and reuses it when only
    /// `n_modes` changes.
    ///
    /// (1) A cold call (`prior = None`) assembles fresh (`reused_assembly ==
    ///     false`), Completes, and donates a `new_warm_state` that downcasts to a
    ///     `ModalAnalysisCache` whose `key` matches the inputs' `ModalCacheKey`.
    /// (2) Feeding that cache back as `prior` with IDENTICAL geometry + material +
    ///     element_order but a DIFFERENT `n_modes` HITs the cache
    ///     (`reused_assembly == true`), Completes, and returns the NEW mode count
    ///     — the assembly was amortized across the `n_modes` change (the PRD
    ///     amortization goal).
    ///
    /// RED: `run_modal_analysis` / `ModalTrampolineRun` / `ModalAnalysisCache` do
    /// not exist until step-6.
    #[test]
    fn run_modal_analysis_caches_and_reuses_assembly_across_n_modes() {
        let handle = CancellationHandle::new();

        // ── (1) cold call → fresh assembly, donates a matching cache ──────────
        let inputs2 = modal_inputs(0.02, 0.05, 0.1, STEEL_DENSITY, 2, None);
        let run1: ModalTrampolineRun = run_modal_analysis(&inputs2, None, &handle);
        assert!(
            !run1.reused_assembly,
            "cold call (prior None) must assemble fresh"
        );
        assert_eq!(
            modes_len(&run1.outcome),
            2,
            "cold call returns n_modes = 2 modes"
        );

        let ComputeOutcome::Completed { new_warm_state, .. } = &run1.outcome else {
            panic!("cold call must Complete, got {:?}", run1.outcome);
        };
        let cache: &ModalAnalysisCache = new_warm_state
            .as_ref()
            .expect("a Completed outcome must donate a warm state")
            .downcast_ref::<ModalAnalysisCache>()
            .expect("donated warm state must be a ModalAnalysisCache");
        // Inputs' (K,M) key: steel (E = 205e9, ν = 0.29), P1 → discriminant 0.
        let expected_key = ModalCacheKey::new(0.02, 0.05, 0.1, 205e9, 0.29, STEEL_DENSITY, 0);
        assert!(
            cache.key.matches(&expected_key),
            "donated cache key must match the inputs' (K,M) key",
        );

        // ── (2) feed the cache back, differing only in n_modes → HIT ──────────
        let prior = cache.clone().into_opaque_state().0;
        let inputs4 = modal_inputs(0.02, 0.05, 0.1, STEEL_DENSITY, 4, None);
        let run2 = run_modal_analysis(&inputs4, Some(&prior), &handle);
        assert!(
            run2.reused_assembly,
            "inputs differing only in n_modes must HIT the cached assembly",
        );
        assert_eq!(
            modes_len(&run2.outcome),
            4,
            "a cache HIT still returns the newly-requested n_modes = 4",
        );
    }

    /// step-7κ (RED → GREEN in step-8): the cache key discriminates EXACTLY the
    /// `(K, M)`-determining inputs — geometry + material + element_order — and
    /// nothing else.
    ///
    /// With a prior `ModalAnalysisCache` built for geometry L1 + steel + P1, drive
    /// `run_modal_analysis` with that cache as `prior`:
    /// (a) DIFFERENT geometry (length L2 ≠ L1) → MISS — a stale `K`/`M` must never
    ///     be served for a different shape.
    /// (b) DIFFERENT material density → MISS — the consistent mass `M` depends on ρ.
    /// (c) DIFFERENT element_order (P2 vs the P1 prior) → MISS — task 4066: P2
    ///     assembles a distinct `K`/`M` and node count.
    /// (d) SAME geometry + material + element_order, changing ONLY `n_modes` → HIT.
    #[test]
    fn run_modal_analysis_cache_key_discriminates_km_inputs_only() {
        let handle = CancellationHandle::new();
        let (l1, w, h) = (0.02_f64, 0.05_f64, 0.1_f64);

        // Prior cache: geometry L1 + steel + P1.
        let cold = run_modal_analysis(
            &modal_inputs(l1, w, h, STEEL_DENSITY, 3, None),
            None,
            &handle,
        );
        let ComputeOutcome::Completed { new_warm_state, .. } = &cold.outcome else {
            panic!("prior cold call must Complete, got {:?}", cold.outcome);
        };
        let prior = new_warm_state
            .as_ref()
            .expect("cold call must donate a cache")
            .downcast_ref::<ModalAnalysisCache>()
            .expect("donated state must be a ModalAnalysisCache")
            .clone()
            .into_opaque_state()
            .0;

        // (a) different length → MISS (re-assembled).
        let a = run_modal_analysis(
            &modal_inputs(l1 * 2.0, w, h, STEEL_DENSITY, 3, None),
            Some(&prior),
            &handle,
        );
        assert!(
            !a.reused_assembly,
            "different geometry must re-assemble (no stale K/M)"
        );

        // (b) different density → MISS.
        let b = run_modal_analysis(
            &modal_inputs(l1, w, h, STEEL_DENSITY * 1.1, 3, None),
            Some(&prior),
            &handle,
        );
        assert!(
            !b.reused_assembly,
            "different density must re-assemble (M depends on ρ)"
        );

        // (c) different element_order (P2 vs the P1 prior) → MISS.
        let p2 = Value::Enum {
            type_name: "ElementOrder".to_string(),
            variant: "P2".to_string(),
            payload: vec![],
        };
        let c = run_modal_analysis(
            &modal_inputs(l1, w, h, STEEL_DENSITY, 3, Some(p2)),
            Some(&prior),
            &handle,
        );
        assert!(
            !c.reused_assembly,
            "P2 must re-assemble against a P1-built prior (distinct K/M per task 4066)",
        );

        // (d) only n_modes differs → HIT.
        let d = run_modal_analysis(
            &modal_inputs(l1, w, h, STEEL_DENSITY, 5, None),
            Some(&prior),
            &handle,
        );
        assert!(
            d.reused_assembly,
            "changing only n_modes must HIT the cached assembly"
        );
    }

    /// step-9 (RED → GREEN in step-10): cooperative cancellation in
    /// `run_modal_analysis`.
    ///
    /// (a) A pre-cancelled handle short-circuits to `ComputeOutcome::Cancelled`
    ///     (before the costly eigensolve completes). (b) Regression: a fresh
    ///     handle still Completes — the added coarse polls don't break the happy
    ///     path.
    ///
    /// RED: the core ignores the handle until step-10, so a pre-cancelled run
    /// still Completes (assertion (a) fails).
    #[test]
    fn run_modal_analysis_honors_cancellation() {
        let inputs = modal_inputs(0.02, 0.05, 0.1, STEEL_DENSITY, 2, None);

        // (a) pre-cancelled → Cancelled.
        let cancelled = CancellationHandle::new();
        cancelled.cancel();
        let run = run_modal_analysis(&inputs, None, &cancelled);
        assert!(
            matches!(run.outcome, ComputeOutcome::Cancelled),
            "a pre-cancelled handle must yield ComputeOutcome::Cancelled, got {:?}",
            run.outcome,
        );
        assert!(!run.reused_assembly, "a cancelled run reuses nothing");

        // (b) fresh handle → Completed (the polls leave the happy path intact).
        let fresh = CancellationHandle::new();
        let ok = run_modal_analysis(&inputs, None, &fresh);
        assert!(
            matches!(ok.outcome, ComputeOutcome::Completed { .. }),
            "a fresh handle must Complete, got {:?}",
            ok.outcome,
        );
    }

    /// step-7 (RED → GREEN in step-8): the P2 (`ElementOrder::P2`) path of
    /// `solve_modal_core`.
    ///
    /// A STRUCTURAL pin, not an accuracy check — the headline P2 modal-frequency
    /// accuracy gate lives in `reify-solver-elastic`'s
    /// `tests/modal_benchmarks.rs` (which can call `solve_eigen_dense` directly;
    /// this eval-side test only proves the orchestration runs the quadratic path
    /// end-to-end and returns a well-shaped result).
    ///
    /// The same coarse root-clamped cantilever fixture as the P1 pin above,
    /// solved with `ElementOrder::P2`. P2 promotion inserts edge-midpoint nodes,
    /// so the solve must operate over the PROMOTED node set:
    ///   • `result.n_nodes` equals the promoted node count, strictly greater than
    ///     the P1 count (proving the promotion ran, not the P1 mesh);
    ///   • the exact P2 consistent mass `M` is PD enough that the generalized
    ///     eigensolve completes (converged, no Cholesky panic) — the
    ///     degree-4-exact integration guarantee from steps 1–2;
    ///   • frequencies are finite, strictly positive, ascending, with one
    ///     full-DOF mode shape (length `3·n_nodes_p2`) per frequency.
    ///
    /// BCs are built over the PROMOTED node set (clamping the `x ≈ 0` root face by
    /// coordinate so the new edge-midpoint nodes on the face are caught too). The
    /// same promoted `(nodes_p2, tets_p2)` is then passed to `solve_modal_core` as
    /// a `ModalMesh::P2`, so the BC DOF indices line up with the assembled K/M node
    /// numbering by construction (a single shared promotion, no internal re-walk).
    ///
    /// RED: `solve_modal_core` has no `element_order` parameter / no P2 branch yet
    /// (compile-fail).
    #[test]
    fn solve_modal_core_p2_path_returns_well_shaped_promoted_result() {
        let length = 0.02_f64; // X — beam axis (short → coarse promoted mesh)
        let width = 0.05_f64; // Y — width
        let height = 0.1_f64; // Z — bending axis

        let mesh = build_beam_mesh(length, width, height);

        // Promote once with the shared helper; the SAME promoted mesh is handed to
        // solve_modal_core (as ModalMesh::P2) AND used to build the BCs, so the BC
        // DOF indices match the assembled K/M node numbering exactly.
        let (nodes_p2, tets_p2) = promote_tets_to_p2(&mesh.nodes, &mesh.tets);
        assert!(
            nodes_p2.len() > mesh.nodes.len(),
            "P2 promotion must add edge-midpoint nodes: {} !> {}",
            nodes_p2.len(),
            mesh.nodes.len(),
        );

        // Clamp the x ≈ 0 root face over the PROMOTED node set (catches P2
        // edge-midpoints by coordinate).
        let mut bcs = Vec::new();
        for (n, coord) in nodes_p2.iter().enumerate() {
            if coord[0] <= 1e-9 {
                for axis in 0..3 {
                    bcs.push(DirichletBc {
                        dof: 3 * n + axis,
                        value: 0.0,
                    });
                }
            }
        }
        assert!(
            !bcs.is_empty(),
            "fixture must clamp at least one root-face DOF"
        );

        let eigen_opts = EigenSolverOptions {
            n_modes: 3,
            tol: 1e-8,
            max_iters: 200,
            sigma: 0.0,
        };

        let result: ModalCoreResult = solve_modal_core(
            ModalMesh::P2 {
                nodes: &nodes_p2,
                tets: &tets_p2,
            },
            STEEL_DENSITY,
            &steel(),
            [0.0, 0.0, 1.0], // reference_direction; unused by this assertion
            &bcs,
            &eigen_opts,
        );

        // (a) n_nodes is the PROMOTED P2 count (> the P1 count) — the P2 branch
        //     assembled K/M over the promoted mesh, not the P1 one.
        assert_eq!(
            result.n_nodes,
            nodes_p2.len(),
            "P2 result.n_nodes must equal the promoted node count {}",
            nodes_p2.len(),
        );

        // (b) ≥ 1 mode returned and (d) the eigensolve converged — the exact P2
        //     mass is PD, so the generalized solve completes without panicking.
        assert!(
            !result.frequencies.is_empty(),
            "expect ≥ 1 P2 mode; got {}",
            result.frequencies.len(),
        );
        assert!(result.converged, "P2 generalized eigensolve must converge");

        // (c) frequencies finite, strictly positive, ascending.
        for (i, &f) in result.frequencies.iter().enumerate() {
            assert!(
                f.is_finite() && f > 0.0,
                "P2 frequency[{i}] = {f} must be finite and strictly positive",
            );
        }
        for w in result.frequencies.windows(2) {
            assert!(
                w[0] <= w[1],
                "P2 frequencies must be sorted ascending: {} > {}",
                w[0],
                w[1],
            );
        }

        // (e) one full-DOF mode shape per frequency, each length 3·n_nodes_p2.
        assert_eq!(
            result.phi_full.len(),
            result.frequencies.len(),
            "one full mode shape per returned P2 frequency",
        );
        for (i, phi) in result.phi_full.iter().enumerate() {
            assert_eq!(
                phi.len(),
                3 * result.n_nodes,
                "P2 mode {i} shape length must be 3·n_nodes_p2 = {}",
                3 * result.n_nodes,
            );
        }
    }

    /// step-5 (RED → GREEN in step-6): mass-normalization invariant.
    ///
    /// On the same coarse root-clamped fixture, after normalization each mode
    /// must have unit M-generalized mass `φ_free_iᵀ·M_free·φ_free_i = 1` (sound
    /// by construction: φ is divided by √(generalized mass) — pinned at 1e-12),
    /// and distinct modes must be M-orthogonal `φ_iᵀ·M_free·φ_j ≈ 0` (looser
    /// 1e-8: depends on the solver's orthogonalization, not a by-construction
    /// identity). RED: the raw eigenvectors carry arbitrary scale, so the
    /// diagonal generalized mass is not 1.
    #[test]
    fn solve_modal_core_modes_are_mass_normalized() {
        let length = 0.02_f64;
        let width = 0.05_f64;
        let height = 0.1_f64;

        let mesh = build_beam_mesh(length, width, height);
        let (bcs, _constrained) = clamp_x_min_face(&mesh.nodes);
        let eigen_opts = EigenSolverOptions {
            n_modes: 3,
            tol: 1e-8,
            max_iters: 200,
            sigma: 0.0,
        };

        let result: ModalCoreResult = solve_modal_core(
            ModalMesh::P1(&mesh),
            STEEL_DENSITY,
            &steel(),
            [0.0, 0.0, 1.0], // reference_direction; unused by this assertion
            &bcs,
            &eigen_opts,
        );

        assert!(!result.phi_free.is_empty(), "expect at least 1 mode");

        // (a) Diagonal: unit M-generalized mass (by construction, 1e-12).
        for (i, phi_i) in result.phi_free.iter().enumerate() {
            let m_ii = m_quadratic_form(&result.m_free, phi_i, phi_i);
            assert!(
                (m_ii - 1.0).abs() < 1e-12,
                "mode {i}: φᵀMφ = {m_ii}, expected 1.0 within 1e-12",
            );
        }

        // (b) Off-diagonal: cross-mode M-orthogonality (solver-dependent, 1e-8).
        for i in 0..result.phi_free.len() {
            for j in (i + 1)..result.phi_free.len() {
                let m_ij =
                    m_quadratic_form(&result.m_free, &result.phi_free[i], &result.phi_free[j]);
                assert!(
                    m_ij.abs() < 1e-8,
                    "modes {i},{j}: φ_iᵀMφ_j = {m_ij}, expected ≈ 0 within 1e-8",
                );
            }
        }
    }

    /// step-7 (RED → GREEN in step-8): participation-mass completeness identity.
    ///
    /// On the coarse root-clamped fixture solved for the FULL spectrum
    /// (`n_modes = n_free`, dense path), the per-mode effective masses must
    /// satisfy the Parseval/completeness identity for the reference direction
    /// `d`:
    ///
    /// ```text
    /// Σ_i (φ_free_iᵀ·M_free·d_free)²  =  d_freeᵀ·M_free·d_free
    /// ```
    ///
    /// i.e. `Σ_i participation_mass[i]` equals the total translational mass of
    /// the free DOFs along `d` — EXACTLY, because a complete M-orthonormal basis
    /// resolves the identity `Σ_i φ_i φ_iᵀ M = I`. Each φ is mass-normalized
    /// (φᵀMφ = 1, step 6) and the clamped fixture's eigenvalues are distinct, so
    /// the eigenvectors are mutually M-orthogonal and the basis is M-orthonormal.
    /// This pins the participation computation and the normalization together
    /// with a deterministic, by-construction-exact assertion (design_decision
    /// #5; avoids the fuzzy "≥99% capture" bound).
    ///
    /// RED: `participation_mass` (and the `reference_direction` parameter) are
    /// absent until step 8.
    #[test]
    fn solve_modal_core_participation_mass_satisfies_completeness() {
        let length = 0.02_f64;
        let width = 0.05_f64;
        let height = 0.1_f64;
        // Bending (Z) direction; a unit vector so the identity's RHS is the
        // exact total Z-translational mass of the free DOFs.
        let reference_direction = [0.0_f64, 0.0, 1.0];

        let mesh = build_beam_mesh(length, width, height);
        let (bcs, constrained_dofs) = clamp_x_min_face(&mesh.nodes);
        let n_dofs = 3 * mesh.nodes.len();
        let n_free = n_dofs - constrained_dofs.len();
        assert!(n_free > 0, "fixture must leave at least one free DOF");

        // Full spectrum: request every free mode so {φ_i} is a complete basis.
        let eigen_opts = EigenSolverOptions {
            n_modes: n_free,
            tol: 1e-8,
            max_iters: 200,
            sigma: 0.0,
        };

        let result: ModalCoreResult = solve_modal_core(
            ModalMesh::P1(&mesh),
            STEEL_DENSITY,
            &steel(),
            reference_direction,
            &bcs,
            &eigen_opts,
        );

        // Precondition: the dense path returned the entire free spectrum (so the
        // completeness sum is over a complete basis, not a truncated one).
        assert_eq!(
            result.participation_mass.len(),
            n_free,
            "full-spectrum solve must return n_free = {n_free} effective masses",
        );

        // Rebuild d_free (the reference direction broadcast to each free node's
        // translational DOFs; axis = full DOF index mod 3) from the same clamp,
        // independently of the solver's internal map.
        let mut is_constrained = vec![false; n_dofs];
        for &g in &constrained_dofs {
            is_constrained[g] = true;
        }
        let full_of_free: Vec<usize> = (0..n_dofs).filter(|&g| !is_constrained[g]).collect();
        let d_free: Vec<f64> = full_of_free
            .iter()
            .map(|&g| reference_direction[g % 3])
            .collect();

        // RHS: total translational mass of the free DOFs along d.
        let total_mass = m_quadratic_form(&result.m_free, &d_free, &d_free);
        assert!(
            total_mass > 0.0,
            "reference-direction mass must be positive"
        );

        // LHS: Σ_i participation_mass[i] = Σ_i (φ_iᵀ M d)².
        let captured: f64 = result.participation_mass.iter().sum();

        assert!(
            (captured - total_mass).abs() < 1e-9,
            "completeness identity: Σ participation = {captured}, total mass = \
             {total_mass}, |Δ| = {} exceeds 1e-9",
            (captured - total_mass).abs(),
        );
    }

    /// step-9 (RED → GREEN in step-10): rigid-body-mode diagnostic.
    ///
    /// An UNCONSTRAINED fixture (empty BCs) admits the six rigid-body modes of a
    /// free 3-D body (ω ≈ 0). The dense generalized path handles the singular
    /// `K_free` (no up-front Cholesky), so requesting `n_modes = n_free/2`
    /// (≥ 42, forcing the dense regime for this `n_free = 84` mesh) returns them
    /// as the lowest modes. `solve_modal_core` must (a) return ≥ 1 mode with
    /// ω ≈ 0 and (b) surface a `Warning` diagnostic whose message starts
    /// `"W_ModalRigidBodyMode"`.
    ///
    /// The near-zero tolerance (1.0 rad/s ≈ 0.16 Hz) sits in the measured
    /// 7-decade gap between the rigid modes (ω ≤ ~1e-2 rad/s) and the first
    /// flexible mode (ω ≥ ~1e5 rad/s). RED: the `diagnostics` field is absent.
    #[test]
    fn solve_modal_core_flags_rigid_body_modes_when_unconstrained() {
        let length = 0.02_f64;
        let width = 0.05_f64;
        let height = 0.1_f64;

        let mesh = build_beam_mesh(length, width, height);
        let n_free = 3 * mesh.nodes.len(); // empty BCs → all DOFs free
        // n_modes ≥ n_free/2 forces solve_generalized_eigen's dense regime
        // (n ≤ max(64, 2·n_modes)), avoiding the shift-invert Cholesky panic on
        // the singular (rigid-body) K_free.
        let eigen_opts = EigenSolverOptions {
            n_modes: n_free / 2,
            tol: 1e-8,
            max_iters: 200,
            sigma: 0.0,
        };

        let result: ModalCoreResult = solve_modal_core(
            ModalMesh::P1(&mesh),
            STEEL_DENSITY,
            &steel(),
            [0.0, 0.0, 1.0],
            &[], // unconstrained
            &eigen_opts,
        );

        // (a) at least one returned mode is a rigid-body mode (ω ≈ 0).
        let omega = |f: f64| 2.0 * std::f64::consts::PI * f;
        let rigid_count = result
            .frequencies
            .iter()
            .filter(|&&f| is_rigid_body_mode(omega(f), 1.0))
            .count();
        assert!(
            rigid_count >= 1,
            "unconstrained body must expose ≥1 rigid-body mode (ω≈0); got {rigid_count}",
        );

        // (b) a W_ModalRigidBodyMode Warning is surfaced.
        let has_rigid_warning = result.diagnostics.iter().any(|d| {
            d.severity == Severity::Warning && d.message.starts_with("W_ModalRigidBodyMode")
        });
        assert!(
            has_rigid_warning,
            "expected a Warning starting \"W_ModalRigidBodyMode\"; got {:?}",
            result.diagnostics,
        );
    }

    /// step-9 (RED → GREEN in step-10): convergence-shortfall diagnostic.
    ///
    /// Requesting more modes than the free-DOF count can yield (`n_modes` ≫
    /// `n_free` on the clamped fixture) makes the eigensolver return fewer modes
    /// than requested (`converged == false`). `solve_modal_core` must surface a
    /// `Warning` diagnostic whose message starts `"W_ModalConvergence"`. The
    /// clamped fixture has no rigid-body modes, isolating this signal. RED: the
    /// `diagnostics` field is absent.
    #[test]
    fn solve_modal_core_flags_convergence_shortfall_when_over_requested() {
        let length = 0.02_f64;
        let width = 0.05_f64;
        let height = 0.1_f64;

        let mesh = build_beam_mesh(length, width, height);
        let (bcs, constrained) = clamp_x_min_face(&mesh.nodes);
        let n_free = 3 * mesh.nodes.len() - constrained.len();

        // Request far more modes than exist → the dense path returns only n_free.
        let eigen_opts = EigenSolverOptions {
            n_modes: n_free + 64,
            tol: 1e-8,
            max_iters: 200,
            sigma: 0.0,
        };

        let result: ModalCoreResult = solve_modal_core(
            ModalMesh::P1(&mesh),
            STEEL_DENSITY,
            &steel(),
            [0.0, 0.0, 1.0],
            &bcs,
            &eigen_opts,
        );

        assert!(
            result.frequencies.len() < eigen_opts.n_modes,
            "fixture must return fewer modes than requested to trigger the warning",
        );

        let has_conv_warning = result.diagnostics.iter().any(|d| {
            d.severity == Severity::Warning && d.message.starts_with("W_ModalConvergence")
        });
        assert!(
            has_conv_warning,
            "expected a Warning starting \"W_ModalConvergence\"; got {:?}",
            result.diagnostics,
        );
    }

    /// #7602: `converged` can now be false with every requested mode returned
    /// — a pair failed the eigensolver's post-solve residual check — and the
    /// warning must say THAT, not "returned 2 of 2 … partial".
    ///
    /// (a) A shortfall alone keeps today's text verbatim.
    #[test]
    fn modal_convergence_warning_keeps_the_shortfall_text_verbatim() {
        let d = modal_convergence_warning(1, 2, 0).expect("a shortfall warns");
        assert_eq!(d.severity, Severity::Warning);
        assert!(d.code.is_none(), "the convergence warning stays uncoded");
        assert_eq!(
            d.message,
            "W_ModalConvergence: eigensolver returned 1 of 2 requested modes; \
             the result is partial (raise max_iters/tol or lower n_modes).",
        );
    }

    /// (b) Every mode returned, some unverified: name the residual-check
    /// failure, and never call the result partial.
    #[test]
    fn modal_convergence_warning_names_unverified_modes_without_calling_them_partial() {
        let d = modal_convergence_warning(2, 2, 1).expect("an unverified mode warns");
        assert_eq!(d.severity, Severity::Warning);
        assert!(d.code.is_none(), "the convergence warning stays uncoded");
        assert!(d.message.starts_with("W_ModalConvergence:"), "{}", d.message);
        assert!(
            d.message.contains(
                "1 of the 2 returned modes failed the eigensolver's post-solve residual check"
            ),
            "{}",
            d.message,
        );
        assert!(d.message.contains("not verified eigenpairs"), "{}", d.message);
        assert!(!d.message.contains("partial"), "{}", d.message);
        assert!(!d.message.contains("returned 2 of 2"), "{}", d.message);
    }

    /// (c) Both at once: one diagnostic carrying both facts.
    #[test]
    fn modal_convergence_warning_carries_both_facts_in_one_diagnostic() {
        let d = modal_convergence_warning(2, 3, 1).expect("both conditions warn");
        assert!(d.message.starts_with("W_ModalConvergence:"), "{}", d.message);
        assert!(d.message.contains("returned 2 of 3 requested modes"), "{}", d.message);
        assert!(
            d.message.contains(
                "1 of the 2 returned modes failed the eigensolver's post-solve residual check"
            ),
            "{}",
            d.message,
        );
    }

    /// (d) Neither: no warning.
    #[test]
    fn modal_convergence_warning_is_silent_on_a_verified_full_result() {
        assert!(modal_convergence_warning(2, 2, 0).is_none());
    }

    /// Amendment (suggestion 1 / robustness): an under-constrained model must NOT
    /// panic the engine, regardless of mesh size.
    ///
    /// The production trampoline uses the default `n_modes = 10`. On a mesh whose
    /// free-DOF count exceeds `max(64, 2·n_modes) = 64`, the size heuristic alone
    /// would route to `solve_eigen_shift_invert`, whose up-front Cholesky PANICS
    /// on the singular `K_free` of a no/insufficient-supports model. The
    /// under-constraint guard (constrained DOFs < 6 rigid-body modes → force the
    /// dense path) must keep the solve graceful: it returns a result and surfaces
    /// the `W_ModalRigidBodyMode` diagnostic instead of crashing.
    ///
    /// This fixture has `n_free = 84 > 64` with empty BCs (0 constrained DOFs),
    /// so pre-fix it took the panicking shift-invert path under the default
    /// `n_modes` — unlike `solve_modal_core_flags_rigid_body_modes_when_unconstrained`,
    /// which masks the bug by hand-picking `n_modes = n_free/2` to force dense.
    #[test]
    fn solve_modal_core_unconstrained_default_n_modes_does_not_panic() {
        let length = 0.02_f64;
        let width = 0.05_f64;
        let height = 0.1_f64;
        let mesh = build_beam_mesh(length, width, height);
        assert!(
            3 * mesh.nodes.len() > 64,
            "fixture must exceed the dense-regime threshold to exercise the guard",
        );

        // Production default n_modes; empty BCs → 0 constrained DOFs (< 6).
        let eigen_opts = EigenSolverOptions {
            n_modes: 10,
            tol: 1e-8,
            max_iters: 200,
            sigma: 0.0,
        };

        let result: ModalCoreResult = solve_modal_core(
            ModalMesh::P1(&mesh),
            STEEL_DENSITY,
            &steel(),
            [0.0, 0.0, 1.0],
            &[], // unconstrained → singular K_free
            &eigen_opts,
        );

        // Graceful: ≥ 1 mode returned (no panic) and the rigid-body warning fires.
        assert!(
            !result.frequencies.is_empty(),
            "under-constrained solve must still return modes (not panic)",
        );
        let has_rigid_warning = result.diagnostics.iter().any(|d| {
            d.severity == Severity::Warning && d.message.starts_with("W_ModalRigidBodyMode")
        });
        assert!(
            has_rigid_warning,
            "expected a W_ModalRigidBodyMode Warning for the under-constrained \
             model; got {:?}",
            result.diagnostics,
        );
    }

    /// Amendment (review suggestions 1 + 4): the shared body of the two
    /// over-ceiling degeneracy tests below.
    ///
    /// `pinned_only_large_mesh_does_not_exhaust_memory` and
    /// `unconstrained_large_mesh_force_dense_still_respects_ceiling` reach the
    /// same branch of [`solve_generalized_eigen`] by the two different routes its
    /// doc advertises, and were near-verbatim copies of each other: same mesh,
    /// same knobs, same preconditions, same three assertion groups. Only the BC
    /// vector differs, so only the BC vector stays at the call site.
    ///
    /// Builds the 1.0 × 0.05 × 0.1 m mesh both routes need (large enough that
    /// `n_free` clears [`DENSE_FALLBACK_MAX_DIM`] by a wide margin), solves with
    /// the production default knobs, and asserts the full over-ceiling contract:
    ///
    ///   1. NO eigenpairs are returned — the branch degenerates rather than
    ///      densifying an `n_free²` system (`solve_eigen_dense` allocates ≈ 32·n²
    ///      bytes and costs O(n³)).
    ///   2. The explanatory `W_ModalRigidBodyMode` ceiling Warning is present and
    ///      names the offending `n_free`, so an empty spectrum is never silent.
    ///   3. The companion `E_ModalNoModesComputed` **Error** is present — the
    ///      amendment for review suggestion 2. A no-modes outcome must not pass
    ///      an `errors.is_empty()` gate, because stdlib `first_frequency` indexes
    ///      `modes[0]` and an out-of-bounds index is a silent `Undef`.
    ///   4. Backstop: wall clock. Not a benchmark — the point is that the O(n³)
    ///      dense path was genuinely SKIPPED, not merely relabelled, so a future
    ///      regression that re-densified while still emitting the right text
    ///      would be caught here.
    fn over_ceiling_mesh() -> BeamMesh {
        build_beam_mesh(1.0_f64, 0.05_f64, 0.1_f64)
    }

    /// See [`over_ceiling_mesh`] for what this asserts and why. `label` names the
    /// route under test so a failure says which one broke.
    fn assert_over_ceiling_degenerate(mesh: &BeamMesh, bcs: &[DirichletBc], label: &str) {
        let n_free = 3 * mesh.nodes.len() - bcs.len();
        assert!(
            n_free > DENSE_FALLBACK_MAX_DIM,
            "[{label}] fixture must sit ABOVE the dense-fallback ceiling \
             ({DENSE_FALLBACK_MAX_DIM}) for the guard to be under test; \
             got n_free = {n_free}",
        );

        // Production default knobs (the trampoline's own).
        let eigen_opts = EigenSolverOptions {
            n_modes: 10,
            tol: 1e-8,
            max_iters: 200,
            sigma: 0.0,
        };

        let started = std::time::Instant::now();
        let result: ModalCoreResult = solve_modal_core(
            ModalMesh::P1(mesh),
            STEEL_DENSITY,
            &steel(),
            [0.0, 0.0, 1.0],
            bcs,
            &eigen_opts,
        );
        let elapsed = started.elapsed();

        // (1) The degenerate outcome itself.
        assert!(
            result.frequencies.is_empty(),
            "[{label}] above the dense-fallback ceiling the singular solve must \
             return no eigenpairs rather than densifying a {n_free}² system; got \
             {} frequencies: {:?}",
            result.frequencies.len(),
            result.frequencies,
        );

        // (2) The specific ceiling Warning — not merely the shared
        //     `W_ModalRigidBodyMode` prefix, which the per-mode near-zero loop
        //     also emits and which cannot fire here (there are no modes to
        //     inspect).
        let ceiling_diag = result
            .diagnostics
            .iter()
            .find(|d| {
                d.severity == Severity::Warning
                    && d.message.contains("exceeds the dense-fallback ceiling")
            })
            .unwrap_or_else(|| {
                panic!(
                    "[{label}] expected the dense-fallback-ceiling Warning; got {:?}",
                    result.diagnostics,
                )
            });
        assert!(
            ceiling_diag.message.starts_with("W_ModalRigidBodyMode"),
            "[{label}] the ceiling diagnostic must keep the W_ModalRigidBodyMode \
             prefix that assertions and consumer grouping keys are keyed on; got {:?}",
            ceiling_diag.message,
        );
        assert!(
            ceiling_diag.message.contains(&n_free.to_string()),
            "[{label}] the ceiling diagnostic must name the offending n_free = \
             {n_free}; got {:?}",
            ceiling_diag.message,
        );

        // (3) Amendment (review suggestion 2): the companion ERROR. Severity, not
        //     text, is what stops a no-modes result from being walked past by an
        //     `errors.is_empty()` gate, so this asserts the severity explicitly
        //     rather than only the code.
        let error_diag = result
            .diagnostics
            .iter()
            .find(|d| d.message.starts_with("E_ModalNoModesComputed"))
            .unwrap_or_else(|| {
                panic!(
                    "[{label}] a no-modes outcome must raise an \
                     E_ModalNoModesComputed diagnostic — a Warning alone lets an \
                     Undef frequency cell pass every errors.is_empty() gate; got {:?}",
                    result.diagnostics,
                )
            });
        assert_eq!(
            error_diag.severity,
            Severity::Error,
            "[{label}] E_ModalNoModesComputed must be Error severity (that IS the \
             point of it); got {:?}",
            error_diag,
        );
        assert!(
            error_diag.message.contains(&n_free.to_string()),
            "[{label}] the no-modes Error must name the offending n_free = {n_free}; \
             got {:?}",
            error_diag.message,
        );

        // (4) Backstop only — see `over_ceiling_mesh`'s doc.
        assert!(
            elapsed < std::time::Duration::from_secs(60),
            "[{label}] the ceiling guard must not densify a large system; took {elapsed:?}",
        );
    }

    /// A transverse-only pin on the `x_min` face: the Z DOF of every node on
    /// that face and nothing else. No realization emits this set —
    /// `PinTransverse` also anchors the face's lateral DOF — but it is
    /// SINGULAR, which is what the solver-layer tests below need.
    ///
    /// **Amendment (review suggestion 1): built by hand, deliberately.** The two
    /// tests below are about a DOWNSTREAM contract — `solve_modal_core` must
    /// degrade gracefully on a singular `K_free`, whatever produced it — and that
    /// contract is a solver-layer one. Until this amendment they reached it
    /// through the DSL, with `[Pinned("x_min"), Pinned("x_min")]`: a duplicated
    /// support kept the SUPPORT count above 1, so `face_realization` returned
    /// `PinTransverse` on a singly-supported model. That input now clamps (the
    /// duplicate resolves to the SAME face via `face_company` — see
    /// `build_dirichlet_bcs_ignores_duplicate_face_targets`), and no DSL input
    /// reaches this shape any more, which is exactly the point of that fix.
    ///
    /// Constructing the vector directly keeps the solver contract under test
    /// without re-opening the modelling hole that used to be the only way to
    /// express it. The emitted set is bit-identical to what the pre-amendment
    /// fixture produced through `build_dirichlet_bcs`, so the measurements quoted
    /// in the tests below still describe exactly this input.
    fn z_only_x_min_bcs(mesh: &BeamMesh) -> Vec<DirichletBc> {
        mesh.nodes
            .iter()
            .enumerate()
            .filter(|(_, xyz)| xyz[0] <= 1e-9)
            .map(|(n, _)| DirichletBc {
                dof: 3 * n + 2,
                value: 0.0,
            })
            .collect()
    }

    /// Task 6663 / review blocker (a): a transverse-pin-ONLY support set must
    /// not panic.
    ///
    /// The subject is a Z-only set on one face with NO rigid-body anchors,
    /// which is genuinely a mechanism. `eigensolve_modal`'s guard is
    /// `n_dofs - n_free < 6`, which counts CONSTRAINED DOFs rather than
    /// rigid-body modes actually removed: one Z DOF per face node here is
    /// 14 ≥ 6, so `force_dense` stays false, the solve takes the shift-invert
    /// path, and its up-front Cholesky `.expect(...)` PANICS on the singular
    /// `K_free`.
    ///
    /// MEASURED pre-fix on exactly this BC set (debug):
    /// `n_dofs = 84  n_constrained = 14  bcs dofs = [2, 8, 14, 20, 26, 32] …`
    /// (Z-only, stride 6) → `panicked at eigensolve.rs:660: eigensolve: K must
    /// be SPD; sp_cholesky failed … NonPositivePivot { index: 67 }`.
    ///
    /// Same geometry as
    /// `solve_modal_core_unconstrained_default_n_modes_does_not_panic`, which
    /// covers the 0-constrained-DOF sibling case that the count-based guard
    /// *does* catch.
    ///
    /// **Where the BCs come from** (amendment, review suggestion 1): from
    /// [`z_only_x_min_bcs`], not from `build_dirichlet_bcs`. See that helper for
    /// why — in short, this test's subject is the solver's response to a singular
    /// `K_free`, and the DSL spelling that used to produce one is now (correctly)
    /// unreachable. The set is bit-identical either way.
    #[test]
    fn pinned_only_single_face_does_not_panic() {
        let mesh = build_beam_mesh(0.02_f64, 0.05_f64, 0.1_f64);

        let bcs = z_only_x_min_bcs(&mesh);
        assert!(
            bcs.len() >= 6,
            "fixture must constrain ≥ 6 DOFs so the count-based under-constraint \
             guard does NOT fire (that is the whole point); got {}",
            bcs.len(),
        );
        assert!(
            bcs.iter().all(|b| b.dof % 3 == 2),
            "fixture must be transverse (Z) only — that is what leaves K_free \
             singular while constraining ≥ 6 DOFs",
        );
        let n_free = 3 * mesh.nodes.len() - bcs.len();
        assert!(
            n_free > 64,
            "fixture must exceed the dense-regime threshold so the shift-invert \
             path is selected on size; got n_free = {n_free}",
        );
        // Amendment (review suggestion 5): this fixture pins the side of the
        // ceiling BELOW `DENSE_FALLBACK_MAX_DIM`, where the graceful dense
        // fallback is still taken and modes ARE returned. Its sibling,
        // `pinned_only_large_mesh_does_not_exhaust_memory`, pins the side above.
        assert!(
            n_free < DENSE_FALLBACK_MAX_DIM,
            "fixture must sit BELOW the dense-fallback ceiling ({DENSE_FALLBACK_MAX_DIM}) \
             so the graceful dense fallback is exercised; got n_free = {n_free}",
        );

        // Production default knobs (the trampoline's own).
        let eigen_opts = EigenSolverOptions {
            n_modes: 10,
            tol: 1e-8,
            max_iters: 200,
            sigma: 0.0,
        };

        let result: ModalCoreResult = solve_modal_core(
            ModalMesh::P1(&mesh),
            STEEL_DENSITY,
            &steel(),
            [0.0, 0.0, 1.0],
            &bcs,
            &eigen_opts,
        );

        assert!(
            !result.frequencies.is_empty(),
            "a pinned-only (under-constrained) solve must still return modes, \
             not panic",
        );
        let has_rigid_warning = result.diagnostics.iter().any(|d| {
            d.severity == Severity::Warning && d.message.starts_with("W_ModalRigidBodyMode")
        });
        assert!(
            has_rigid_warning,
            "expected a W_ModalRigidBodyMode Warning for the pinned-only model \
             (measured: 4 surviving rigid-body modes — X translation, Y \
             translation, in-plane Z-rotation and the bending-plane Y-rotation); \
             got {:?}",
            result.diagnostics,
        );
        // Amendment (review suggestion 5): BELOW the ceiling the degenerate
        // no-eigenpairs path must NOT be taken, so the explanatory ceiling
        // diagnostic must be absent. Without this the test would still pass if
        // the ceiling were mis-set low enough to swallow this fixture too.
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.message.contains("exceeds the dense-fallback ceiling")),
            "below the ceiling the graceful dense fallback must run — no \
             ceiling diagnostic expected; got {:?}",
            result.diagnostics,
        );
        // Amendment (review suggestion 2): and no no-modes Error either — modes
        // WERE computed here, so the Error must stay scoped to the empty-spectrum
        // outcome rather than firing on any under-constrained model.
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.message.starts_with("E_ModalNoModesComputed")),
            "modes were returned, so the no-modes Error must NOT fire; got {:?}",
            result.diagnostics,
        );
    }

    /// Task 6663 / review blocker (b): the singular-K fallback must not trade a
    /// panic for an OOM.
    ///
    /// `solve_eigen_dense` allocates four `n × n` `Mat`s plus three `Col`s
    /// (≈ 32·n² bytes) and costs O(n³), so the naive fix — "on Cholesky failure
    /// just fall back to dense" — is harmless at the ~70-DOF scale of
    /// [`pinned_only_single_face_does_not_panic`] but a resource bomb at real
    /// mesh sizes (the reviewer's release repro reports a pivot failure at index
    /// 25345; 32·25345² ≈ 20.6 GB, a guaranteed OOM, i.e. strictly WORSE than
    /// today's panic, which the trampoline at least catches into `f1 = Undef`).
    ///
    /// This fixture is `n_free = 2548` (MEASURED: `n_nodes = 854`,
    /// `n_dofs = 2562`, `n_constrained = 14`), comfortably above any defensible
    /// dense-fallback ceiling, so it pins that the guarded path degrades
    /// gracefully instead of densifying. Pre-fix it panics at the same
    /// `eigensolve.rs:660` (`NonPositivePivot { index: 2542 }`) in ~221 ms — RED
    /// as a fast panic, not as a hang.
    ///
    /// This is route 1 into the over-ceiling branch — `try_solve_eigen_shift_invert`
    /// MEASURES K as non-SPD and returns `None`. It constrains 14 DOFs, so
    /// `under_constrained` is false and `force_dense` never becomes true here;
    /// `unconstrained_large_mesh_force_dense_still_respects_ceiling` covers
    /// route 2. The shared contract lives in [`assert_over_ceiling_degenerate`].
    ///
    /// BCs come from [`z_only_x_min_bcs`] rather than `build_dirichlet_bcs` —
    /// see that helper (amendment, review suggestion 1).
    #[test]
    fn pinned_only_large_mesh_does_not_exhaust_memory() {
        let mesh = over_ceiling_mesh();
        let bcs = z_only_x_min_bcs(&mesh);
        let n_free = 3 * mesh.nodes.len() - bcs.len();
        assert!(
            n_free > 2000,
            "fixture must be large enough that a dense fallback would be \
             unacceptable; got n_free = {n_free}",
        );
        assert!(
            bcs.iter().all(|b| b.dof % 3 == 2),
            "route 1 needs a Z-only set: K_free must be SINGULAR while ≥ 6 DOFs \
             are constrained, so that force_dense stays FALSE and the branch is \
             reached by measurement rather than by the count guard",
        );

        assert_over_ceiling_degenerate(&mesh, &bcs, "route 1: measured non-SPD K_free");
    }

    /// Task 6663 / review suggestion 4: the OTHER route into the degenerate
    /// no-eigenpairs branch — `force_dense == true` — must hit the same ceiling.
    ///
    /// [`solve_generalized_eigen`] can reach the over-ceiling branch two ways,
    /// and its doc advertises both:
    ///
    ///   1. `try_solve_eigen_shift_invert` measures K as non-SPD and returns
    ///      `None`. That is what `pinned_only_large_mesh_does_not_exhaust_memory`
    ///      exercises.
    ///   2. `force_dense` short-circuits the factorization attempt entirely
    ///      (constrained DOFs < `RIGID_BODY_DOFS`, the common no-supports error).
    ///      The doc claims routing this through the SAME ceiling "closes a
    ///      pre-existing hazard for free: before task 6663, a no-supports model
    ///      on a large mesh set `force_dense` and walked straight into the dense
    ///      allocation".
    ///
    /// Route 2 was the untested one. An EMPTY BC set on the same 1.0 m mesh gives
    /// 0 constrained DOFs (so `force_dense` is true) and n_free far above the
    /// ceiling — precisely the `force_dense && n > DENSE_FALLBACK_MAX_DIM` corner.
    /// Without this test, a regression that restored `if force_dense { dense }`
    /// AHEAD of the ceiling check would reinstate the resource bomb silently:
    /// every existing test either sits below the ceiling or arrives via route 1.
    #[test]
    fn unconstrained_large_mesh_force_dense_still_respects_ceiling() {
        let mesh = over_ceiling_mesh();

        // No supports at all: 0 constrained DOFs => `under_constrained` (and so
        // `force_dense`) is true, which is what distinguishes this from the
        // pinned-only fixture above.
        let bcs: Vec<DirichletBc> = Vec::new();

        assert_over_ceiling_degenerate(&mesh, &bcs, "route 2: force_dense (no supports)");
    }

    // -----------------------------------------------------------------------
    // β (#7259): a σ that lands on an eigenvalue of the modal pencil
    // -----------------------------------------------------------------------

    /// β (#7259): a σ landing ON an eigenvalue of the pencil comes back from
    /// [`solve_generalized_eigen`] as a RETURNED, typed outcome — not a panic,
    /// and not folded into `singular_k_over_ceiling`.
    ///
    /// # The arm is reachable from ordinary `.ri` input
    ///
    /// Each link re-checked against this tree rather than assumed:
    ///
    /// - `ModalOptions` declares `param shift_frequency : Frequency = 0Hz` as a
    ///   deliberately UNCONSTRAINED, user-settable parameter
    ///   (`crates/reify-compiler/stdlib/modal_analysis.ri`, whose sibling note
    ///   records the "explicitly NOT constrained" discipline);
    /// - [`extract_eigen_knobs`] converts any FINITE `Scalar<Frequency>` to
    ///   σ = (2π·f)² with no clamping — pinned by
    ///   `extract_eigen_knobs_shift_frequency_value_shapes`;
    /// - that value is written straight into the `EigenSolverOptions` literal
    ///   [`run_modal_analysis`] builds, and reaches [`solve_generalized_eigen`]
    ///   with NO clamping anywhere on the path.
    ///
    /// Before this diff the Lanczos path IGNORED σ, so the plumbed value was
    /// inert and the arm really was unreachable — which is what the "unreachable
    /// today" comment this diff deletes recorded, correctly, at the time. β makes
    /// σ live on that path, and a live σ turns a dead field into a reachable
    /// failure.
    #[test]
    fn shift_landing_on_an_eigenvalue_is_returned_not_panicked() {
        const N: usize = 80;
        let (k, m) = laplacian_pencil(N);
        let opts = EigenSolverOptions {
            n_modes: 2,
            tol: 1e-10,
            max_iters: 1000,
            // Exactly λ₃, computed in f64, so `K − σM` is genuinely singular
            // rather than merely ill-conditioned.
            sigma: laplacian_lambda(N, 3),
        };
        // K is SPD, so `KNotSpd` cannot fire and confound the result; and
        // n = 80 > max(64, 2·n_modes) = 64, so the small-model dense arm — which
        // forms no `K − σM` at all, and on which C6 is satisfied vacuously — is
        // genuinely bypassed.
        assert!(
            N > 64.max(2 * opts.n_modes),
            "the fixture must bypass the small-model dense arm, or it tests \
             nothing about the shifted factorization",
        );

        let outcome = solve_generalized_eigen(&k, &m, opts.clone(), false);

        // One assertion, two claims — which is the point of the sum type. It
        // must NAME the offending σ (so the caller can say WHICH shift was
        // refused), and it must not be `SingularKOverCeiling`, which δ (#7261)
        // forbids here by name: that fault's remedy is "add supports", and this
        // model's supports are perfectly fine.
        assert_eq!(
            outcome.fault,
            ModalSolveFault::ShiftAtEigenvalue(opts.sigma),
            "a refused shift must be carried out of band as its own fault",
        );

        // The degenerate result itself: this branch computed nothing, and says so
        // rather than handing back a plausible-looking spectrum.
        assert!(
            outcome.result.eigenvalues.is_empty(),
            "a refused shift must yield NO eigenpairs; got {:?}",
            outcome.result.eigenvalues,
        );
        assert_eq!(outcome.result.n_converged, 0);
        assert!(!outcome.result.converged);
        assert_eq!(
            outcome.result.shift, opts.sigma,
            "the degenerate result must still report the σ that was attempted",
        );
        assert!(
            outcome.result.shift_skipped_modes,
            "no spectrum was computed here, so C5 forbids ESTABLISHING `false` — \
             the conservative answer is the only one this branch has evidence for",
        );
    }

    /// The step-14 pencil wrapped in the smallest [`ModalAssembly`] that
    /// [`eigensolve_modal`] accepts, so the refusal can be driven through the
    /// DIAGNOSTIC-PRODUCING path and not only through the solver call.
    ///
    /// `eigensolve_modal` reads `K`/`M` over `3·n_nodes` DOFs and projects out
    /// the constrained ones, so the free block is sized backwards from the pencil
    /// wanted: 29 nodes → 87 DOFs, minus the 7 TRAILING DOFs the BCs pin →
    /// `n_free = 80`. The free block of a tridiagonal matrix under a trailing
    /// constraint set is its leading principal submatrix, so `K_free` is exactly
    /// `tridiag(−1, 2, −1)` at 80 and `M_free` exactly `I` — the closed form
    /// `λ_k = 2(1 − cos(kπ/81))` survives the projection intact, which is what
    /// still lets σ be placed exactly on λ₃.
    ///
    /// SEVEN constrained DOFs, not six: `n_free = 80` needs `n_dofs ≡ 0 (mod 3)`
    /// and 87 is the smallest such size above 86. Any count ≥ `RIGID_BODY_DOFS`
    /// would do — what matters is that `under_constrained` stays FALSE, because
    /// the cheap no-supports fast path would otherwise set `force_dense` and
    /// bypass the shifted factorization entirely, leaving the fixture testing
    /// nothing.
    fn laplacian_modal_assembly() -> (ModalAssembly, Vec<DirichletBc>) {
        laplacian_modal_assembly_sized(29, 80)
    }

    /// [`laplacian_modal_assembly`] at a caller-chosen size, so a test can pick
    /// which DISPATCH ARM of [`solve_generalized_eigen`] it exercises — the two
    /// arms compute `shift_skipped_modes` by structurally different predicates
    /// (absence-based and exact on the dense arm, Cholesky/LU-based and
    /// conservative on the Lanczos arm), so one arm's coverage is not the
    /// other's.
    ///
    /// The constraint set is always the TRAILING `n_dofs − n_free` DOFs, which
    /// keeps `K_free` the leading principal submatrix of the tridiagonal and so
    /// keeps the closed form [`laplacian_lambda`]`(n_free, k)` exact.
    fn laplacian_modal_assembly_sized(
        n_nodes: usize,
        n_free: usize,
    ) -> (ModalAssembly, Vec<DirichletBc>) {
        let n_dofs = 3 * n_nodes;
        let (k_full, m_full) = laplacian_pencil(n_dofs);
        let bcs: Vec<DirichletBc> = (n_free..n_dofs)
            .map(|dof| DirichletBc { dof, value: 0.0 })
            .collect();
        assert!(
            n_dofs - bcs.len() == n_free && bcs.len() >= 6,
            "the fixture must leave n_free = {n_free} free DOFs while keeping \
             `under_constrained` false",
        );
        let assembly = ModalAssembly {
            mass_matrix_norm: frobenius_norm(&m_full),
            stiffness_matrix_norm: frobenius_norm(&k_full),
            k_full,
            m_full,
            n_nodes,
        };
        (assembly, bcs)
    }

    /// β (#7259): a σ on an eigenvalue reaches the AUTHOR as an `Error`, and as
    /// neither of the two diagnoses that would be confidently wrong.
    ///
    /// The out-of-band carrier from step-15 is invisible until something says
    /// so, and an empty mode set that raises nothing is a SILENT WRONG ANSWER:
    /// every frequency reads `Undef` (stdlib `first_frequency` is
    /// `result.modes[0].frequency`, and an out-of-bounds index is `Undef`) while
    /// `errors.is_empty()` still passes. That is the failure
    /// `E_ModalNoModesComputed` was itself introduced to close, so the refusal is
    /// not optional polish.
    ///
    /// # The negative half is the point
    ///
    /// `W_ModalRigidBodyMode` and `E_ModalNoModesComputed` both tell an author to
    /// "add supports that remove all six rigid-body modes"; `W_ModalConvergence`
    /// tells them to "raise max_iters/tol or lower n_modes". This model's
    /// supports are fine and its budget is ample — its only fault is where σ was
    /// placed — so each of the three is a confidently wrong remedy, which is
    /// exactly what δ (#7261) forbids by name. Asserting only the positive half
    /// would pass on an implementation that emitted the new Error ALONGSIDE all
    /// three, which is the likeliest way to get this subtly wrong.
    ///
    /// # Severity, not wording
    ///
    /// The refusal must be an `Error`: INV-SF-2 (`error-severity-exits-nonzero`)
    /// is what makes `reify eval` exit non-zero, and a refusal that exits 0 is
    /// not a refusal. The assertions key on the message PREFIX plus the attached
    /// `DiagnosticCode` — the convention the file's existing
    /// `message.starts_with("E_ModalNoModesComputed")` assertions already follow
    /// — never on the full prose, which δ will extend.
    #[test]
    fn shift_on_an_eigenvalue_refuses_without_blaming_the_supports() {
        const N_FREE: usize = 80;
        let (assembly, bcs) = laplacian_modal_assembly();
        let sigma = laplacian_lambda(N_FREE, 3);
        let eigen_opts = EigenSolverOptions {
            n_modes: 2,
            tol: 1e-10,
            max_iters: 1000,
            sigma,
        };

        let result = eigensolve_modal(&assembly, [0.0, 0.0, 1.0], &bcs, &eigen_opts);

        let errors: Vec<&Diagnostic> = result
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert_eq!(
            errors.len(),
            1,
            "a refused shift must raise EXACTLY ONE Error — the refusal itself, \
             and none of the under-constrained diagnoses; got {:?}",
            result.diagnostics,
        );
        let refusal = errors[0];
        assert!(
            refusal.message.starts_with("E_ShiftAtEigenvalue:"),
            "the refusal must carry the E_ShiftAtEigenvalue prefix consumers key \
             on; got {:?}",
            refusal.message,
        );
        assert!(
            refusal.message.contains(&sigma.to_string()),
            "the refusal must NAME the offending σ = {sigma} so the author knows \
             which shift to move; got {:?}",
            refusal.message,
        );
        assert_eq!(
            refusal.code,
            Some(reify_core::DiagnosticCode::ShiftAtEigenvalue),
            "the refusal must carry the code α minted for exactly this consumer, \
             so a machine reader need not parse the prose; got {:?}",
            refusal.code,
        );
        assert_eq!(
            refusal.severity,
            Severity::Error,
            "INV-SF-2: a refusal that exits 0 is not a refusal",
        );

        // The negative half.
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.message.starts_with("W_ModalRigidBodyMode")),
            "this model's supports are fine — σ's placement is the fault — so no \
             rigid-body diagnosis may fire; got {:?}",
            result.diagnostics,
        );
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.message.starts_with("E_ModalNoModesComputed")),
            "the no-modes Error tells an author to add supports, which is the \
             wrong remedy for a misplaced σ; got {:?}",
            result.diagnostics,
        );
        // The THIRD wrong remedy, and the easiest to ship by accident: a refused
        // solve also has `converged == false`, so the convergence-shortfall
        // warning would otherwise fire beside the refusal and advise "raise
        // max_iters/tol or lower n_modes" — advice that cannot help a σ sitting
        // on an eigenvalue, and that contradicts the refusal standing next to it.
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.message.starts_with("W_ModalConvergence")),
            "a refused solve is not a PARTIAL one, and none of max_iters/tol/\
             n_modes is the remedy for a misplaced σ; got {:?}",
            result.diagnostics,
        );

        // σ = 0 CONTROL, same fixture: the refusal must be specific to where σ
        // was put, not raised by every shifted-capable solve.
        let control = eigensolve_modal(
            &assembly,
            [0.0, 0.0, 1.0],
            &bcs,
            &EigenSolverOptions {
                sigma: 0.0,
                ..eigen_opts
            },
        );
        assert!(
            !control
                .diagnostics
                .iter()
                .any(|d| d.message.starts_with("E_ShiftAtEigenvalue")),
            "σ = 0 on the same pencil is a healthy solve; got {:?}",
            control.diagnostics,
        );
        assert!(
            !control.frequencies.is_empty(),
            "the control must actually solve, or it cannot witness that the \
             refusal is about σ rather than about the fixture",
        );
    }

    /// Every `W_ShiftSkippedModes` diagnostic on a modal result, keyed on the
    /// typed code rather than on prose — the convention this file's existing
    /// shift assertions already follow.
    fn shift_skipped_warnings(result: &ModalCoreResult) -> Vec<&Diagnostic> {
        result
            .diagnostics
            .iter()
            .filter(|d| d.code == Some(reify_core::DiagnosticCode::ShiftSkippedModes))
            .collect()
    }

    /// δ (#7261): the shift-provenance warning must not stand beside a solve
    /// that returned NOTHING.
    ///
    /// `solve_generalized_eigen` sets `shift_skipped_modes` from
    /// `conservative_shift_provenance(sigma)` — i.e. `sigma != 0.0` — on the
    /// refused branch, because that branch computed no spectrum and C5 forbids
    /// ESTABLISHING `false` without evidence. So the flag is `true` here while
    /// the result holds ZERO eigenpairs.
    ///
    /// Emitting "the result is a window around sigma" beside "the solve returned
    /// nothing" is a confidently wrong statement about a result that does not
    /// exist — the same defect class as `W_ModalConvergence` standing beside the
    /// refusal and advising "raise max_iters", which β already fences off. The
    /// gate therefore keys on the FAULT, not on the flag and not on σ.
    ///
    /// The `E_ShiftAtEigenvalue` half is asserted too, so this test cannot pass
    /// by the refusal itself having regressed into a silent success.
    #[test]
    fn shift_skipped_modes_is_not_claimed_beside_a_refused_solve() {
        const N_FREE: usize = 80;
        let (assembly, bcs) = laplacian_modal_assembly();
        let sigma = laplacian_lambda(N_FREE, 3);

        let result = eigensolve_modal(
            &assembly,
            [0.0, 0.0, 1.0],
            &bcs,
            &EigenSolverOptions {
                n_modes: 2,
                tol: 1e-10,
                max_iters: 1000,
                sigma,
            },
        );

        assert!(
            result.frequencies.is_empty(),
            "the premise of this test is a solve that returned nothing; got {:?}",
            result.frequencies,
        );
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.code == Some(reify_core::DiagnosticCode::ShiftAtEigenvalue)),
            "the refusal must still be raised, or this test passes for the wrong \
             reason; got {:?}",
            result.diagnostics,
        );
        assert!(
            shift_skipped_warnings(&result).is_empty(),
            "a refused solve holds no eigenpairs, so it cannot be described as a \
             window around σ; got {:?}",
            shift_skipped_warnings(&result),
        );
    }

    /// δ (#7261): σ = 0 can never raise the shift-provenance warning.
    ///
    /// `shift_provenance_from_factorization` and `conservative_shift_provenance`
    /// both start from `sigma != 0.0`, so the flag is unconditionally `false` on
    /// an unshifted solve. Pins that the warning is about WHERE σ was put, not
    /// raised by every shift-capable solve — and asserts the control actually
    /// solved, since a silent empty result would witness nothing.
    #[test]
    fn shift_skipped_modes_is_silent_at_sigma_zero() {
        let (assembly, bcs) = laplacian_modal_assembly();

        let result = eigensolve_modal(
            &assembly,
            [0.0, 0.0, 1.0],
            &bcs,
            &EigenSolverOptions {
                n_modes: 2,
                tol: 1e-10,
                max_iters: 1000,
                sigma: 0.0,
            },
        );

        assert!(
            !result.frequencies.is_empty(),
            "the control must actually solve, or it witnesses nothing",
        );
        assert!(
            shift_skipped_warnings(&result).is_empty(),
            "an unshifted solve skips nothing by construction; got {:?}",
            shift_skipped_warnings(&result),
        );
    }

    /// δ (#7261): THE DISCRIMINATING NEGATIVE — σ ≠ 0 below the first mode is
    /// silent.
    ///
    /// With `0 < σ < λ₁`, `K − σM` stays positive definite, so Cholesky
    /// SUCCEEDS and `shift_provenance_from_factorization` ESTABLISHES `false`
    /// from real evidence rather than defaulting to it. Nothing was skipped:
    /// the returned set is still the bottom of the spectrum.
    ///
    /// A naive `if sigma != 0.0` emission would wrongly fire here. This test is
    /// what pins that δ READS the C5 flag rather than re-deriving a rule of its
    /// own from σ, and it is the guard rail that keeps the fault gate from being
    /// written too wide.
    #[test]
    fn shift_skipped_modes_is_silent_for_a_shift_below_the_first_mode() {
        const N_FREE: usize = 80;
        let (assembly, bcs) = laplacian_modal_assembly();
        let sigma = laplacian_lambda(N_FREE, 1) / 2.0;

        let result = eigensolve_modal(
            &assembly,
            [0.0, 0.0, 1.0],
            &bcs,
            &EigenSolverOptions {
                n_modes: 2,
                tol: 1e-10,
                max_iters: 1000,
                sigma,
            },
        );

        assert!(
            !result.frequencies.is_empty(),
            "a shift below λ₁ is a healthy solve and must return modes; got {:?}",
            result.diagnostics,
        );
        assert!(
            shift_skipped_warnings(&result).is_empty(),
            "no eigenvalue lies between 0 and σ = {sigma}, so nothing was \
             skipped; got {:?}",
            shift_skipped_warnings(&result),
        );
    }

    /// δ (#7261): the positive case at unit granularity, independent of the FEA
    /// fixture.
    ///
    /// σ placed strictly BETWEEN λ₃ and λ₄ with `n_modes = 2` makes `K − σM`
    /// indefinite: Cholesky fails, LU wins, and
    /// `shift_provenance_from_factorization` reports `true` — while the solve
    /// still returns modes, so there is a real result to describe as a window.
    /// The midpoint keeps σ off both eigenvalues, so this exercises the skipped
    /// path rather than β's refusal.
    #[test]
    fn shift_skipped_modes_warns_once_for_a_shift_above_the_first_mode() {
        const N_FREE: usize = 80;
        let (assembly, bcs) = laplacian_modal_assembly();
        let sigma = (laplacian_lambda(N_FREE, 3) + laplacian_lambda(N_FREE, 4)) / 2.0;

        let result = eigensolve_modal(
            &assembly,
            [0.0, 0.0, 1.0],
            &bcs,
            &EigenSolverOptions {
                n_modes: 2,
                tol: 1e-10,
                max_iters: 1000,
                sigma,
            },
        );

        assert!(
            !result.frequencies.is_empty(),
            "this is a SUCCESSFUL shifted solve — the window it returns is the \
             thing the warning describes; got {:?}",
            result.diagnostics,
        );

        let warnings = shift_skipped_warnings(&result);
        assert_eq!(
            warnings.len(),
            1,
            "a skipped-mode window must be reported EXACTLY once; got {:?}",
            result.diagnostics,
        );
        assert_eq!(
            warnings[0].severity,
            Severity::Warning,
            "inspecting a band around σ is legitimate, so this stays advisory",
        );
        assert!(
            warnings[0].message.starts_with("W_ShiftSkippedModes:"),
            "consumers key on the prefix, not the prose; got {:?}",
            warnings[0].message,
        );
        assert!(
            warnings[0].message.contains(&sigma.to_string()),
            "the warning must NAME σ = {sigma} so a reader never has to infer \
             which shift produced the window; got {:?}",
            warnings[0].message,
        );
    }

    /// Amendment (suggestion 1): the window claim is gated on a RESULT THAT
    /// EXISTS, over the whole input cube.
    ///
    /// Asserted on [`shift_window_is_reportable`] directly, for the same reason
    /// [`rigid_body_mode_diagnostic`] is: one corner — `fault == None` with a
    /// `true` flag and ZERO modes — is not reachable through `eigensolve_modal`
    /// today, because `try_solve_eigen_shift_invert` folds a zero-converged
    /// shifted solve into `ShiftAtEigenvalue` (`shift_is_numerically_singular`
    /// answers `true` for an empty eigenvalue list). MEASURED: every starved
    /// shifted solve reachable from here — σ ∈ {5, 10, 10², 10⁴, 10⁸} on the
    /// n_free = 80 pencil at `tol = 1e-300, max_iters = 1` — came back carrying
    /// `E_ShiftAtEigenvalue`, never an empty success.
    ///
    /// Driving the predicate directly is therefore the only way to pin that
    /// corner, and pinning it is the point: it is what makes the emptiness test
    /// survive #7617 splitting that refusal's two causes, after which the corner
    /// goes live. The two REACHABLE empty results keep their own end-to-end
    /// tests below.
    #[test]
    fn shift_window_is_reportable_only_for_a_non_empty_result_at_no_fault() {
        let faults = [
            ModalSolveFault::None,
            ModalSolveFault::SingularKOverCeiling,
            ModalSolveFault::ShiftAtEigenvalue(2.5),
        ];
        for flag in [false, true] {
            for fault in faults {
                for n_modes_returned in [0_usize, 1, 7] {
                    let expected =
                        flag && fault == ModalSolveFault::None && n_modes_returned > 0;
                    assert_eq!(
                        shift_window_is_reportable(flag, fault, n_modes_returned),
                        expected,
                        "flag = {flag}, fault = {fault:?}, modes = {n_modes_returned}: \
                         a window claim is legitimate ONLY when the C5 flag is set, \
                         nothing faulted, and there is a mode set to describe",
                    );
                }
            }
        }
    }

    /// Amendment (suggestion 3): the OTHER empty-at-σ≠0 result — the
    /// over-ceiling degenerate return — is suppressed too.
    ///
    /// `solve_generalized_eigen`'s last arm sets `shift_skipped_modes` from
    /// `conservative_shift_provenance(σ)` exactly as the refusal does, so the
    /// flag is `true` here while the result holds no eigenpairs. This is the arm
    /// where the suppression matters MOST: it already pushes a
    /// `W_ModalRigidBodyMode` AND an `E_ModalNoModesComputed`, both saying "add
    /// supports", so a leaked window claim would stack a third, contradictory
    /// remedy on top of them.
    ///
    /// Driven with fewer than `RIGID_BODY_DOFS` constrained DOFs (which sets
    /// `force_dense`) above [`DENSE_FALLBACK_MAX_DIM`], the two conditions that
    /// arm requires. Two-sided like its refusal sibling: the Error is asserted
    /// PRESENT so this cannot pass by the degenerate return having regressed
    /// into a silent success.
    #[test]
    fn shift_skipped_modes_is_not_claimed_beside_an_over_ceiling_result() {
        // 350 nodes → 1050 free DOFs > DENSE_FALLBACK_MAX_DIM = 1024, with ZERO
        // constrained DOFs so `under_constrained` (< 6) sets `force_dense`.
        const N_NODES: usize = 350;
        let n_dofs = 3 * N_NODES;
        assert!(
            n_dofs > DENSE_FALLBACK_MAX_DIM,
            "the fixture must sit ABOVE the dense-fallback ceiling",
        );
        let (k_full, m_full) = laplacian_pencil(n_dofs);
        let assembly = ModalAssembly {
            mass_matrix_norm: frobenius_norm(&m_full),
            stiffness_matrix_norm: frobenius_norm(&k_full),
            k_full,
            m_full,
            n_nodes: N_NODES,
        };

        let result = eigensolve_modal(
            &assembly,
            [0.0, 0.0, 1.0],
            &[],
            &EigenSolverOptions {
                n_modes: 2,
                tol: 1e-10,
                max_iters: 1000,
                sigma: 1.5,
            },
        );

        assert!(
            result.frequencies.is_empty(),
            "the premise of this test is a degenerate return with no modes; got {:?}",
            result.frequencies,
        );
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.message.starts_with("E_ModalNoModesComputed")),
            "the over-ceiling refusal must still be raised, or this test passes \
             for the wrong reason; got {:?}",
            result.diagnostics,
        );
        assert!(
            shift_skipped_warnings(&result).is_empty(),
            "this result holds no eigenpairs and already carries an \"add \
             supports\" remedy; a window claim would be a third, contradictory \
             one; got {:?}",
            shift_skipped_warnings(&result),
        );
    }

    /// Amendment (suggestion 4): the DENSE arm's provenance reaches the warning
    /// too.
    ///
    /// The two dispatch arms compute `shift_skipped_modes` by structurally
    /// different predicates — the dense arm's
    /// `any_eigenvalue_skipped_between_zero_and_shift` is ABSENCE-based and
    /// exact, the Lanczos arm's `shift_provenance_from_factorization` is
    /// Cholesky/LU-based and conservative. Every other test here (and the
    /// committed `.ri` fixture pair, deliberately sized to n_free = 504) routes
    /// to the Lanczos arm, so without this one the dense half of the emission is
    /// wired but unwitnessed.
    ///
    /// `n_free = 63 ≤ max(64, 2·n_modes)` takes the small-model dense arm before
    /// any factorization is attempted. σ between λ₃ and λ₄ with `n_modes = 2`
    /// selects {λ₃, λ₄} and leaves λ₁, λ₂ inside `(0, σ)` and ABSENT — exactly
    /// the condition that predicate tests.
    #[test]
    fn shift_skipped_modes_warns_once_on_the_dense_path() {
        const N_NODES: usize = 23;
        const N_FREE: usize = 63;
        const N_MODES: usize = 2;
        assert!(
            N_FREE <= 64.max(2 * N_MODES),
            "the fixture must take the SMALL-MODEL DENSE arm, or it witnesses \
             the same Lanczos predicate every other test already covers",
        );
        let (assembly, bcs) = laplacian_modal_assembly_sized(N_NODES, N_FREE);
        let sigma = (laplacian_lambda(N_FREE, 3) + laplacian_lambda(N_FREE, 4)) / 2.0;

        let result = eigensolve_modal(
            &assembly,
            [0.0, 0.0, 1.0],
            &bcs,
            &EigenSolverOptions {
                n_modes: N_MODES,
                tol: 1e-10,
                max_iters: 1000,
                sigma,
            },
        );

        assert_eq!(
            result.frequencies.len(),
            N_MODES,
            "the dense arm returns the whole spectrum and selects from it, so \
             this is a SUCCESSFUL solve with a real window to describe; got {:?}",
            result.diagnostics,
        );
        let warnings = shift_skipped_warnings(&result);
        assert_eq!(
            warnings.len(),
            1,
            "λ₁ and λ₂ lie in (0, σ) and are absent from the selected set, so \
             the dense path's exact predicate must report the window EXACTLY \
             once; got {:?}",
            result.diagnostics,
        );
        assert!(
            warnings[0].message.contains(&sigma.to_string()),
            "the warning must NAME σ = {sigma} on this arm too; got {:?}",
            warnings[0].message,
        );
    }

    /// The exact σ = 0 rendering of [`rigid_body_mode_diagnostic`], as every
    /// existing caller and assertion reads it today. Any change to
    /// `RIGID_BODY_OMEGA_TOL`, to the `{omega:.3e}` / `{tol:.1e}` formats or to
    /// the clause order moves this string, which is the point.
    const RIGID_BODY_MESSAGE_AT_SIGMA_ZERO: &str =
        "W_ModalRigidBodyMode: mode 0 has near-zero angular frequency \
         ω = 0.000e0 rad/s (≤ 1.0e0); the model \
         may be under-constrained (rigid-body or spurious mode).";

    /// δ (#7261): the UNSHIFTED rigid-body message does not move.
    ///
    /// Asserted as full equality rather than by prefix: this is a regression
    /// floor for every existing consumer of the unshifted path, and step-8's
    /// optional shift clause must be strictly additive.
    #[test]
    fn rigid_body_diagnostic_at_sigma_zero_is_unchanged() {
        let d = rigid_body_mode_diagnostic(0, 0.0, 1.0, 0.0);
        assert_eq!(
            d.message, RIGID_BODY_MESSAGE_AT_SIGMA_ZERO,
            "the σ = 0 rendering is today's, byte for byte",
        );
    }

    /// δ (#7261): at σ ≠ 0, "add supports" must not be the standing remedy.
    ///
    /// MEASURED on the `shift_invert_modal_*` fixture geometry: with σ set to
    /// that model's own λ₁ (13996484663.660404), `reify eval` returns
    /// `f1 = 0 Hz` and emits the rigid-body warning above. The model's supports
    /// are perfectly fine — the zero mode is a spurious artifact of a
    /// near-singular `K − σM` — so the σ-blind loop hands the author a remedy
    /// that is wrong for a fault entirely about WHERE σ was put. That is the
    /// confidently-wrong-diagnosis class this leaf is forbidden to create, and
    /// it is reachable only because β + δ made σ live.
    ///
    /// The `W_ModalRigidBodyMode:` prefix and the leading clause are KEPT — β's
    /// negative assertions and consumer grouping keys depend on them — and the
    /// shift note is APPENDED. The appended prose itself is not asserted, only
    /// that σ is named in it: the remedy's wording is free to improve.
    #[test]
    fn rigid_body_diagnostic_at_a_shifted_solve_names_the_shift() {
        let sigma = 13996484663.660404_f64;
        let d = rigid_body_mode_diagnostic(0, 0.0, 1.0, sigma);

        assert!(
            d.message.starts_with("W_ModalRigidBodyMode:"),
            "the prefix is a consumer grouping key and must survive; got {:?}",
            d.message,
        );
        assert!(
            d.message.starts_with(RIGID_BODY_MESSAGE_AT_SIGMA_ZERO),
            "the shift note must EXTEND the one template, not replace it — two \
             templates for one condition drift; got {:?}",
            d.message,
        );
        assert!(
            d.message.contains(&sigma.to_string()),
            "the appended clause must NAME σ = {sigma}, or the author cannot tell \
             which shift to move; got {:?}",
            d.message,
        );
        assert!(
            d.message.len() > RIGID_BODY_MESSAGE_AT_SIGMA_ZERO.len(),
            "σ ≠ 0 must say strictly MORE than σ = 0; got {:?}",
            d.message,
        );
    }

    /// δ (#7261): severity and code are unchanged at both shifts.
    ///
    /// This stays the advisory it is, and α minted exactly THREE codes for this
    /// PRD — `ShiftSkippedModes`, `ShiftAtEigenvalue` and
    /// `FirstModeNotInShiftedResult`. This is none of them; do not invent a
    /// fourth.
    #[test]
    fn rigid_body_diagnostic_stays_an_uncoded_warning_at_every_shift() {
        for sigma in [0.0, 13996484663.660404_f64] {
            let d = rigid_body_mode_diagnostic(0, 0.0, 1.0, sigma);
            assert_eq!(
                d.severity,
                Severity::Warning,
                "σ = {sigma}: this stays advisory",
            );
            assert_eq!(d.code, None, "σ = {sigma}: no fourth code is minted here");
        }
    }

    /// Build a minimal `ElasticMaterial`-shaped `Value::StructureInstance` with
    /// the usual elastic fields, optionally carrying a `density` scalar. Mirrors
    /// the runtime material shape the trampoline reads (cf. buckling's
    /// `extract_material`): `youngs_modulus : Scalar<Pressure>`,
    /// `poisson_ratio : Real`, and (when `Some`) `density : Scalar<MassDensity>`.
    fn material_with_density(density: Option<f64>) -> Value {
        let mut fields: Vec<(String, Value)> = vec![
            (
                "youngs_modulus".to_string(),
                Value::Scalar {
                    si_value: 205e9,
                    dimension: DimensionVector::PRESSURE,
                },
            ),
            ("poisson_ratio".to_string(), Value::Real(0.29)),
        ];
        if let Some(d) = density {
            fields.push((
                "density".to_string(),
                Value::Scalar {
                    si_value: d,
                    dimension: DimensionVector::MASS_DENSITY,
                },
            ));
        }
        Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: "ElasticMaterial".to_string(),
            version: 1,
            fields: fields.into_iter().collect(),
        }))
    }

    /// [`material_with_density`] plus a `loss_factor`, i.e. a material that
    /// conforms to `trait Damped` (materials_fea.ri, task #6877) — the input
    /// `MaterialDamping` requires. `Steel_AISI_1045`'s real η is 0.0006.
    ///
    /// Kept separate from [`material_with_density`] rather than adding an
    /// `Option` param to it: every existing caller of that helper is asserting
    /// behaviour for a material that does NOT conform to `Damped`, which is a
    /// meaningful state (it is the B8 rejection case), so widening it would
    /// blur exactly the distinction task #6878 turns on.
    fn damped_material(eta: f64) -> Value {
        let Value::StructureInstance(mut data) = material_with_density(Some(STEEL_DENSITY)) else {
            unreachable!("material_with_density returns a StructureInstance")
        };
        data.type_name = "Steel_AISI_1045".to_string();
        data.fields.insert("loss_factor".to_string(), Value::Real(eta));
        Value::StructureInstance(data)
    }

    /// The plan every descriptor that contributes NO damping resolves to
    /// (`Absent` / `NoDamping`, and the `Unsupported` degrade). Named once so
    /// the B4 "pre-#6878 descriptors are byte-identical" assertions read as one
    /// claim rather than three coincident struct literals.
    const UNDAMPED_PLAN: ModalDampingPlan = ModalDampingPlan {
        zeta_material: 0.0,
        alpha: 0.0,
        beta: 0.0,
    };

    /// Assert the density-guard short-circuit: the returned outcome is a
    /// `Completed` carrying (a) an `Error` diagnostic whose message starts
    /// `"E_ModalNoMassMatrix"` and (b) a degenerate `ModalResult` whose `modes`
    /// list is empty (no eigenproblem was solved). No panic on any path.
    fn assert_no_mass_degenerate(outcome: ComputeOutcome) {
        let ComputeOutcome::Completed {
            result,
            diagnostics,
            ..
        } = outcome
        else {
            panic!("expected a Completed degenerate outcome, got a non-Completed variant");
        };

        // (a) an Error diagnostic identifies the no-mass-matrix condition.
        let has_err = diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.starts_with("E_ModalNoMassMatrix"));
        assert!(
            has_err,
            "expected an Error starting \"E_ModalNoMassMatrix\"; got {diagnostics:?}",
        );

        // (b) the result is a degenerate ModalResult with an empty modes list.
        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!("expected a ModalResult StructureInstance, got {other:?}"),
        };
        assert_eq!(
            data.type_name, "ModalResult",
            "degenerate result must be a ModalResult, got {}",
            data.type_name,
        );
        match data.fields.get("modes") {
            Some(Value::List(modes)) => assert!(
                modes.is_empty(),
                "degenerate ModalResult.modes must be empty; got {} modes",
                modes.len(),
            ),
            other => {
                panic!("expected ModalResult.modes to be an (empty) Value::List, got {other:?}")
            }
        }
    }

    /// step-11 (RED → GREEN in step-12): no-mass-matrix density guard at the
    /// trampoline boundary.
    ///
    /// The consistent mass matrix `M` cannot be assembled without a positive
    /// mass density, and `Kφ = λMφ` is meaningless with no `M`. So the
    /// trampoline's density-extraction entry must short-circuit — emit an
    /// `E_ModalNoMassMatrix` Error and a degenerate empty-modes `ModalResult` —
    /// when the material carries no usable `density` (missing or ≤ 0), rather
    /// than panicking or assembling/eigensolving. A positive density passes the
    /// guard and yields `Ok(density)` (PRD diagnostics; design_decision #6:
    /// message-based, `code: None`).
    ///
    /// RED: `extract_density_or_degenerate` is absent until step 12.
    #[test]
    fn trampoline_density_guard_flags_missing_or_nonpositive_density() {
        // (a) missing `density` field → degenerate + E_ModalNoMassMatrix.
        match extract_density_or_degenerate(&material_with_density(None)) {
            Err(outcome) => assert_no_mass_degenerate(outcome),
            Ok(d) => panic!("missing density must short-circuit; got Ok({d})"),
        }

        // (b) zero density → degenerate (≤ 0 fails the guard).
        match extract_density_or_degenerate(&material_with_density(Some(0.0))) {
            Err(outcome) => assert_no_mass_degenerate(outcome),
            Ok(d) => panic!("zero density must short-circuit; got Ok({d})"),
        }

        // (c) negative density → degenerate.
        match extract_density_or_degenerate(&material_with_density(Some(-1.0))) {
            Err(outcome) => assert_no_mass_degenerate(outcome),
            Ok(d) => panic!("negative density must short-circuit; got Ok({d})"),
        }

        // (d) positive density → Ok(density), no short-circuit.
        match extract_density_or_degenerate(&material_with_density(Some(7850.0))) {
            Ok(got) => assert!(
                (got - 7850.0).abs() < 1e-9,
                "positive density must pass through unchanged; got {got}",
            ),
            Err(_) => panic!("positive density must pass the guard"),
        }
    }

    // -- suggestion 2: trampoline extraction-helper + shaping coverage --------

    /// Build a `Value::StructureInstance` with the given `type_name` and fields
    /// (the `StructureTypeId(u32::MAX)` registry-free sentinel the trampoline
    /// uses). Shared constructor for the option/support/damping fixtures below.
    fn struct_instance(type_name: &str, fields: Vec<(String, Value)>) -> Value {
        Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: type_name.to_string(),
            version: 1,
            fields: fields.into_iter().collect(),
        }))
    }

    /// The `target` a support authored as `face(beam, "<target>")` evaluates
    /// to: a Face selector whose single Named leaf is `target`.
    fn face_target(target: &str) -> Value {
        reify_test_support::selector_fixtures::named_leaf_selector(
            reify_core::ty::SelectorKind::Face,
            target,
        )
    }

    /// A `FixedSupport { target }` instance — the runtime support shape
    /// `support_targets` reads to discriminate the BC realization.
    fn fixed_support(target: &str) -> Value {
        struct_instance("FixedSupport", vec![("target".to_string(), face_target(target))])
    }

    /// A `PinnedSupport { target }` instance — same field shape as
    /// [`fixed_support`], differing ONLY in `type_name`, which is exactly why
    /// `support_targets` has to read the kind off `type_name` (task 6663).
    fn pinned_support(target: &str) -> Value {
        struct_instance("PinnedSupport", vec![("target".to_string(), face_target(target))])
    }

    /// `ModalOptions { boundary_conditions: supports }`, the only field
    /// `support_targets` reads.
    fn modal_options_with_supports(supports: Vec<Value>) -> Value {
        struct_instance(
            "ModalOptions",
            vec![("boundary_conditions".to_string(), Value::List(supports))],
        )
    }

    /// A typed `target` the interim name read cannot realize — here the
    /// all-faces leaf `faces(beam)` mints — drops the support with a warning
    /// naming it, never silently; a Named-leaf target stays quiet.
    #[test]
    fn support_targets_warns_when_it_drops_a_non_named_target() {
        use reify_core::ty::SelectorKind;
        use reify_ir::value::LeafQuery;
        use reify_test_support::selector_fixtures::leaf_selector;
        use reify_test_support::warn_capturing_subscriber;

        let all_faces = leaf_selector(SelectorKind::Face, LeafQuery::All);
        let unread = struct_instance("PinnedSupport", vec![("target".to_string(), all_faces)]);

        let (subscriber, capture) = warn_capturing_subscriber();
        let targets = tracing::subscriber::with_default(subscriber, || {
            support_targets(&modal_options_with_supports(vec![unread]))
        });
        assert!(
            targets.is_empty(),
            "a non-Named target is not read: {targets:?}"
        );
        capture.assert_count_and_any_message_contains(1, "PinnedSupport.target");

        let (subscriber, capture) = warn_capturing_subscriber();
        tracing::subscriber::with_default(subscriber, || {
            support_targets(&modal_options_with_supports(vec![fixed_support("x_min")]))
        });
        capture.assert_count(0);
    }

    /// Task 5312 (D8): the retired `target: "x_min"` String form is never read;
    /// only the typed Named-leaf target names a face.
    #[test]
    fn support_targets_ignores_a_bare_string_target() {
        let string_target = struct_instance(
            "FixedSupport",
            vec![("target".to_string(), Value::String("x_min".to_string()))],
        );
        assert!(
            support_targets(&modal_options_with_supports(vec![string_target])).is_empty(),
            "a bare String target must contribute no support target"
        );
        assert_eq!(
            support_targets(&modal_options_with_supports(vec![fixed_support("x_min")])),
            vec![(DeclaredSupport::Fixed, "x_min".to_string())],
            "the typed Named-leaf target names its face"
        );
    }

    /// A `RayleighDamping { alpha, beta }` instance — the damped shape
    /// [`classify_damping`] discriminates by `type_name`.
    ///
    /// Fields are DIMENSIONED (`Frequency`, `Time`) to match both the stdlib
    /// declaration (task #6093) and what the migrated corpus evaluates to, so
    /// these fixtures cannot pass on a shape real input no longer produces.
    /// The Rayleigh read stays deliberately tolerant of bare `Real`
    /// (`accept_field_or_bare`); retiring that tolerance belongs to
    /// docs/prds/v0_6/dimension-checked-readers.md.
    fn rayleigh_damping(alpha: f64, beta: f64) -> Value {
        struct_instance(
            "RayleighDamping",
            vec![
                (
                    "alpha".to_string(),
                    Value::Scalar {
                        si_value: alpha,
                        dimension: DimensionVector::FREQUENCY,
                    },
                ),
                (
                    "beta".to_string(),
                    Value::Scalar {
                        si_value: beta,
                        dimension: DimensionVector::TIME,
                    },
                ),
            ],
        )
    }

    /// [`classify_damping`] of options that must decode.
    fn classified(options: &Value) -> DampingKind {
        classify_damping(options).expect("these damping options decode")
    }

    /// Assemble a `ModalOptions`-shaped instance from the given fields.
    fn modal_options(fields: Vec<(String, Value)>) -> Value {
        struct_instance("ModalOptions", fields)
    }

    /// Amendment (review suggestion 3): the shared fixture every
    /// `build_dirichlet_bcs_*` unit test used to re-declare verbatim — the same
    /// 20 × 50 × 100 mm beam mesh, and the same "wrap these supports in a
    /// `ModalOptions` and collect the emitted `dof`s" closure.
    ///
    /// Four tests carried byte-identical copies of that prologue, so a change to
    /// the options shape or to the mesh had to be made in four places. Hoisting
    /// it also makes the mesh a single documented choice rather than a repeated
    /// literal: `build_beam_mesh` derives `nx` from `length / height`, so these
    /// extents give a short, thick beam (nx = 1, nz = 6) whose x_min / x_max /
    /// y_min faces all carry many nodes and SHARE corner nodes — which is what
    /// makes the dedup and superset assertions real signals.
    struct BcFixture {
        mesh: BeamMesh,
        length: f64,
        width: f64,
        height: f64,
    }

    impl BcFixture {
        fn new() -> Self {
            let length = 0.02_f64;
            let width = 0.05_f64;
            let height = 0.1_f64;
            Self {
                mesh: build_beam_mesh(length, width, height),
                length,
                width,
                height,
            }
        }

        fn n_nodes(&self) -> usize {
            self.mesh.nodes.len()
        }

        /// The DOF indices [`build_dirichlet_bcs`] constrains for `supports`,
        /// wrapped in `ModalOptions.boundary_conditions` exactly as the
        /// trampoline presents them.
        fn dof_set(&self, supports: Vec<Value>) -> HashSet<usize> {
            let opts = modal_options(vec![(
                "boundary_conditions".to_string(),
                Value::List(supports),
            )]);
            build_dirichlet_bcs(
                &opts,
                &self.mesh.nodes,
                self.length,
                self.width,
                self.height,
            )
            .bcs
            .iter()
            .map(|b| b.dof)
            .collect()
        }

        /// The `I_ModalPinnedFaceRealization` messages [`build_dirichlet_bcs`]
        /// emits for `supports`, in emission order.
        fn realization_notes(&self, supports: Vec<Value>) -> Vec<String> {
            let opts = modal_options(vec![(
                "boundary_conditions".to_string(),
                Value::List(supports),
            )]);
            build_dirichlet_bcs(
                &opts,
                &self.mesh.nodes,
                self.length,
                self.width,
                self.height,
            )
            .diagnostics
            .into_iter()
            .inspect(|d| {
                assert_eq!(
                    d.severity,
                    Severity::Info,
                    "a BC-realization note must be advisory, never a Warning/Error: {d:?}",
                );
            })
            .map(|d| d.message)
            .collect()
        }

        fn on_x_min(&self, n: usize) -> bool {
            self.mesh.nodes[n][0] <= BC_FIXTURE_EPS
        }

        fn on_x_max(&self, n: usize) -> bool {
            self.mesh.nodes[n][0] >= self.length - BC_FIXTURE_EPS
        }

        /// Either beam-axis end face.
        fn on_end(&self, n: usize) -> bool {
            self.on_x_min(n) || self.on_x_max(n)
        }

        fn on_y_min(&self, n: usize) -> bool {
            self.mesh.nodes[n][1] <= BC_FIXTURE_EPS
        }

        fn on_y_max(&self, n: usize) -> bool {
            self.mesh.nodes[n][1] >= self.width - BC_FIXTURE_EPS
        }

        /// The UNIQUE node at `xyz`, every coordinate matched within
        /// [`BC_FIXTURE_EPS`]. Locates an anchor by coordinate, independently of
        /// the production `nearest_node`, so an anchor that moved is caught
        /// rather than followed.
        fn node_at(&self, xyz: [f64; 3]) -> usize {
            let matches: Vec<usize> = (0..self.n_nodes())
                .filter(|&n| {
                    (0..3).all(|a| (self.mesh.nodes[n][a] - xyz[a]).abs() <= BC_FIXTURE_EPS)
                })
                .collect();
            match matches.as_slice() {
                [n] => *n,
                _ => panic!(
                    "BcFixture::node_at({xyz:?}) must match exactly one mesh node; matched {matches:?}",
                ),
            }
        }
    }

    /// Coordinate tolerance for the face predicates above — the same `1e-9` the
    /// production selector in `per_face_bcs` uses.
    const BC_FIXTURE_EPS: f64 = 1e-9;

    /// Node `n` has all three translational DOFs constrained (a full clamp).
    fn clamped(set: &HashSet<usize>, n: usize) -> bool {
        set.contains(&(3 * n)) && set.contains(&(3 * n + 1)) && set.contains(&(3 * n + 2))
    }

    /// Node `n` has ONLY its transverse (Z) DOF constrained — impossible under a
    /// full clamp, so this is the discriminator between the two realizations.
    fn z_only(set: &HashSet<usize>, n: usize) -> bool {
        set.contains(&(3 * n + 2)) && !set.contains(&(3 * n)) && !set.contains(&(3 * n + 1))
    }

    /// Assert that the nodes `on_face` selects carry the simple-support shape
    /// of a pinned beam end: Z on every node, X on none, and Y on exactly
    /// `{anchor}` — the face's neutral-axis node.
    fn assert_simple_support(
        set: &HashSet<usize>,
        face_nodes: &[usize],
        anchor: usize,
        what: &str,
    ) {
        assert!(
            face_nodes.contains(&anchor),
            "{what}: the lateral anchor node {anchor} must lie on the face being checked",
        );
        assert!(
            face_nodes.iter().all(|&n| set.contains(&(3 * n + 2))),
            "{what}: every node of a pinned beam end must carry its transverse (Z) DOF",
        );
        assert!(
            !face_nodes.iter().any(|&n| set.contains(&(3 * n))),
            "{what}: no node of a pinned beam end may carry its axial (X) DOF — that would \
             clamp the bending rotation",
        );
        let lateral: HashSet<usize> = face_nodes
            .iter()
            .copied()
            .filter(|&n| set.contains(&(3 * n + 1)))
            .collect();
        assert_eq!(
            lateral,
            HashSet::from([anchor]),
            "{what}: a pinned beam end must restrain its lateral (Y) DOF at exactly ONE node, \
             the face's neutral-axis node — a laterally free pinned end is a lateral cantilever",
        );
    }

    /// A `Length` scalar (SI metres), as the trampoline reads geometry inputs.
    fn length_scalar(m: f64) -> Value {
        Value::Scalar {
            si_value: m,
            dimension: DimensionVector::LENGTH,
        }
    }

    /// Amendment (suggestion 2): `extract_eigen_knobs` reads populated fields and
    /// falls back to the PRD §4.3 defaults for missing / malformed / non-struct
    /// inputs.
    #[test]
    fn extract_eigen_knobs_reads_fields_and_falls_back() {
        // Populated: every field present and well-formed.
        let opts = modal_options(vec![
            ("n_modes".to_string(), Value::Int(7)),
            ("tol".to_string(), Value::Real(1e-7)),
            ("max_iters".to_string(), Value::Int(50)),
            ("shift_frequency".to_string(), frequency_scalar(100.0)),
        ]);
        assert_eq!(
            extract_eigen_knobs(&opts),
            (7, 1e-7, 50, frequency_hz_to_eigenvalue(100.0))
        );

        // Missing fields → defaults (10, 1e-9, 200, 0.0).
        assert_eq!(
            extract_eigen_knobs(&modal_options(vec![])),
            (10, 1e-9, 200, 0.0)
        );

        // Malformed: non-positive n_modes clamps to ≥ 1; non-positive tol and
        // non-finite shift_frequency fall back to their defaults.
        let bad = modal_options(vec![
            ("n_modes".to_string(), Value::Int(0)),
            ("tol".to_string(), Value::Real(-1.0)),
            ("shift_frequency".to_string(), frequency_scalar(f64::NAN)),
        ]);
        assert_eq!(extract_eigen_knobs(&bad), (1, 1e-9, 200, 0.0));

        // Non-StructureInstance → all defaults.
        assert_eq!(extract_eigen_knobs(&Value::Undef), (10, 1e-9, 200, 0.0));
    }

    /// A `Frequency` scalar (SI hertz), as `ModalOptions.shift_frequency` arrives.
    fn frequency_scalar(hz: f64) -> Value {
        Value::Scalar {
            si_value: hz,
            dimension: DimensionVector::FREQUENCY,
        }
    }

    /// #6097: `ModalOptions.shift_frequency` is read ONLY as a finite
    /// `Scalar<Frequency>` (Hz) and converted to λ-space through
    /// `frequency_hz_to_eigenvalue`; every other shape is the 0.0 default.
    ///
    /// A bare number or an angular rate is not Hz: reading one would be a silent
    /// 2π / 4π² error — strictly WORSE than dropping the value, because a wrong
    /// shift returns a plausible-looking spectrum from the wrong band. The ctor
    /// gate already rejects those shapes at compile time; this pins the reader.
    ///
    /// Every row also asserts the other three knobs, so the table is provably
    /// scoped to σ: `n_modes`/`tol`/`max_iters` are held at fixed non-default
    /// values that must come back unchanged.
    #[test]
    fn extract_eigen_knobs_shift_frequency_value_shapes() {
        /// The three non-σ knobs, held at non-default values so a regression in
        /// their handling cannot hide behind a default.
        fn with_shift(field: &str, shift: Option<Value>) -> Value {
            let mut fields = vec![
                ("n_modes".to_string(), Value::Int(7)),
                ("tol".to_string(), Value::Real(1e-7)),
                ("max_iters".to_string(), Value::Int(50)),
            ];
            if let Some(shift) = shift {
                fields.push((field.to_string(), shift));
            }
            modal_options(fields)
        }
        let scalar = |si_value: f64, dimension: DimensionVector| Value::Scalar {
            si_value,
            dimension,
        };

        let cases: Vec<(&str, &str, Option<Value>, f64)> = vec![
            // THE FLIP: Hz is read and converted.
            (
                "Scalar<frequency>",
                "shift_frequency",
                Some(frequency_scalar(300.0)),
                frequency_hz_to_eigenvalue(300.0),
            ),
            (
                "Scalar<frequency>(0)",
                "shift_frequency",
                Some(frequency_scalar(0.0)),
                0.0,
            ),
            // Squaring erases the sign.
            (
                "Scalar<frequency>(negative)",
                "shift_frequency",
                Some(frequency_scalar(-300.0)),
                frequency_hz_to_eigenvalue(300.0),
            ),
            // rad/s is NOT Hz.
            (
                "Scalar<angular velocity>",
                "shift_frequency",
                Some(scalar(300.0, DimensionVector::ANGULAR_VELOCITY)),
                0.0,
            ),
            (
                "Scalar<dimensionless>",
                "shift_frequency",
                Some(scalar(1.5, DimensionVector::DIMENSIONLESS)),
                0.0,
            ),
            ("Real", "shift_frequency", Some(Value::Real(2.5)), 0.0),
            ("Int", "shift_frequency", Some(Value::Int(2)), 0.0),
            // The finite guard: σ must be finite or it poisons `K − σM`, whether
            // f itself is non-finite or a finite f's square overflows.
            (
                "Scalar<frequency>(1e200), λ overflows",
                "shift_frequency",
                Some(frequency_scalar(1e200)),
                0.0,
            ),
            (
                "Scalar<frequency>(inf)",
                "shift_frequency",
                Some(frequency_scalar(f64::INFINITY)),
                0.0,
            ),
            (
                "Scalar<frequency>(NaN)",
                "shift_frequency",
                Some(frequency_scalar(f64::NAN)),
                0.0,
            ),
            // The pre-#6097 field name is no longer read.
            ("legacy sigma", "sigma", Some(Value::Real(2.5)), 0.0),
            ("absent", "shift_frequency", None, 0.0),
        ];

        for (label, field, shift, expected) in cases {
            assert_eq!(
                extract_eigen_knobs(&with_shift(field, shift)),
                (7, 1e-7, 50, expected),
                "shift shape {label}: expected σ = {expected} with the other three \
                 knobs untouched",
            );
        }
    }

    /// Amendment (suggestion 2): `extract_reference_direction` normalizes the
    /// vector and falls back to the bending default `[0,0,1]` for missing /
    /// zero-norm / non-struct inputs.
    #[test]
    fn extract_reference_direction_normalizes_and_falls_back() {
        let dir = |x: f64, y: f64, z: f64| {
            modal_options(vec![(
                "reference_direction".to_string(),
                Value::Vector(vec![Value::Real(x), Value::Real(y), Value::Real(z)]),
            )])
        };

        // Non-unit input is normalized to a unit vector.
        let got = extract_reference_direction(&dir(3.0, 0.0, 0.0)).expect("decodes");
        assert!((got[0] - 1.0).abs() < 1e-12 && got[1] == 0.0 && got[2] == 0.0);
        let got = extract_reference_direction(&dir(0.0, 0.0, 2.0)).expect("decodes");
        assert!(got[0] == 0.0 && got[1] == 0.0 && (got[2] - 1.0).abs() < 1e-12);

        // Zero-norm → bending default; missing field → default; non-struct → default.
        assert_eq!(
            extract_reference_direction(&dir(0.0, 0.0, 0.0)),
            Ok([0.0, 0.0, 1.0])
        );
        assert_eq!(
            extract_reference_direction(&modal_options(vec![])),
            Ok([0.0, 0.0, 1.0])
        );
        assert_eq!(
            extract_reference_direction(&Value::Undef),
            Ok([0.0, 0.0, 1.0])
        );
    }

    /// The BARE-`Value::Real` tolerance on the Rayleigh coefficients (the
    /// transitional bare rule of `accept_field_or_bare`), asserted through the
    /// PRODUCTION seam (task #6093
    /// amendment; re-targeted onto `classify_damping` by the #6878 amendment
    /// pass, which deleted the test-only `extract_damping` view this used to be
    /// written against — a witness that pins a `#[cfg(test)]` helper cannot
    /// detect a shipped-behaviour regression).
    ///
    /// Once the `rayleigh_damping` builder above migrated to dimensioned fields
    /// — correctly, since real input no longer produces the bare shape —
    /// nothing else in this crate exercised that arm, so an edit making the
    /// reader reject a bare `Real` would have passed the whole in-crate suite
    /// while the builder's docstring still claimed the tolerance was deliberate
    /// and preserved. Tightening it is a decision owned by
    /// `docs/prds/v0_6/dimension-checked-readers.md`; until that lands
    /// deliberately, this is the witness.
    ///
    /// Scoped to exactly that: the classifier's discrimination between
    /// `Rayleigh` / `NoDamping` / `Absent` is pinned once, by
    /// `mechanism_modal_warns_on_unsupported_damping_descriptor`'s Case C, and
    /// is deliberately not restated here.
    #[test]
    fn classify_damping_tolerates_bare_real_rayleigh_coefficients() {
        let dimensioned =
            modal_options(vec![("damping".to_string(), rayleigh_damping(0.5, 1e-6))]);
        assert_eq!(
            classify_damping(&dimensioned),
            Ok(DampingKind::Rayleigh {
                alpha: 0.5,
                beta: 1e-6
            })
        );

        // Legacy bare-`Real` damping fields still read identically to the
        // dimensioned shape — the reader is dimension-blind by construction.
        let bare = modal_options(vec![(
            "damping".to_string(),
            struct_instance(
                "RayleighDamping",
                vec![
                    ("alpha".to_string(), Value::Real(0.5)),
                    ("beta".to_string(), Value::Real(1e-6)),
                ],
            ),
        )]);
        assert_eq!(
            classify_damping(&bare),
            classify_damping(&dimensioned),
            "classify_damping must fold bare Value::Real fields to the same \
             (alpha, beta) as the dimensioned Value::Scalar fields — \
             the bare tolerance is deliberate and is not this task's \
             to tighten (docs/prds/v0_6/dimension-checked-readers.md)"
        );
    }

    /// Task #6878 (PRD leaf β) step-5: `extract_loss_factor` reads the
    /// per-material hysteretic loss factor η off a material value.
    ///
    /// ## Why this helper is deliberately NON-defensive
    ///
    /// The `ElasticMaterial` decoder treats a MISSING `youngs_modulus` /
    /// `poisson_ratio` as a malformed input, because the type-checker
    /// guarantees both are present on any real `ElasticMaterial`.
    ///
    /// Here the opposite is true and it is MEASURED, not assumed.
    /// `modal_analysis(material : ElasticMaterial, …)`
    /// (`crates/reify-compiler/stdlib/modal_analysis.ri`) does NOT require
    /// `Damped`, so a material with no `loss_factor` reaches the solver and the
    /// compiler cannot catch it — a probe `structure def PlainSteel :
    /// ElasticMaterial { … }` type-checks and evaluates clean today. The absence
    /// of the field is therefore a real, reachable, AUTHOR-CAUSED condition, and
    /// it IS the signal: it means "this material does not conform to `Damped`".
    /// Folding it to `0.0` would reconstruct precisely the silent ζ = 0 that PRD
    /// §C6 forbids, and would do it in the one place designed to prevent it.
    ///
    /// Hence `Option<f64>`, and hence the η = 0 case below: an explicitly
    /// undamped CONFORMER (`loss_factor = 0.0` → `Some(0.0)`) must stay
    /// distinguishable from a NON-conformer (`None`). A bare `f64` cannot carry
    /// that distinction, and collapsing them is the single most likely way to
    /// get this wrong.
    ///
    /// The accepted spellings are `dimensionless_spec`'s: `loss_factor : Real`
    /// is dimensionless, but a dimensionless `Value::Scalar` spelling must not
    /// be mis-read as absent. A value that spec refuses (a dimensioned
    /// `Scalar`, a non-number) is a refused input rather than a non-conformer,
    /// pinned through the trampoline by
    /// `material_damping_refuses_a_loss_factor_the_spec_refuses`.
    ///
    /// RED before step-6: `extract_loss_factor` does not exist.
    #[test]
    fn extract_loss_factor_reads_conformers_and_rejects_non_conformers() {
        /// A material-shaped instance carrying exactly the given `loss_factor`
        /// value. `Steel_AISI_1045`'s real η is 0.0006 (materials_fea.ri).
        fn material_with(loss_factor: Value) -> Value {
            struct_instance(
                "Steel_AISI_1045",
                vec![("loss_factor".to_string(), loss_factor)],
            )
        }

        // ── ACCEPTED: the numeric spellings a stdlib `Real` field can take ──
        assert_eq!(
            extract_loss_factor(&material_with(Value::Real(0.0006))),
            Ok(Some(0.0006)),
            "a `Real` loss_factor — the shape Steel_AISI_1045 actually \
             evaluates to — must read back exactly"
        );
        assert_eq!(
            extract_loss_factor(&material_with(Value::Int(0))),
            Ok(Some(0.0)),
            "an `Int` loss_factor must read as a conforming material, not as \
             absent"
        );
        assert_eq!(
            extract_loss_factor(&material_with(Value::Scalar {
                si_value: 0.02,
                dimension: DimensionVector::DIMENSIONLESS,
            })),
            Ok(Some(0.02)),
            "a dimensionless `Scalar` spelling must read as a conforming \
             material — `loss_factor : Real` is dimensionless, but a Scalar \
             spelling must not be mistaken for absence"
        );

        // η = 0 IS A CONFORMER. This is the boundary most likely to be wrongly
        // folded into the rejection: an explicitly undamped `Damped` material is
        // a completely different author intent from a material that never
        // declared a loss factor at all, even though both give ζ_material = 0.
        assert_eq!(
            extract_loss_factor(&material_with(Value::Real(0.0))),
            Ok(Some(0.0)),
            "η = 0.0 is an explicitly UNDAMPED CONFORMER and must NOT collapse \
             to None — a `Damped` material that declares zero loss is valid \
             input, not a rejection"
        );

        // ── REJECTED: every shape that is not a usable loss factor ──────────
        assert_eq!(
            extract_loss_factor(&struct_instance(
                "PlainSteel",
                vec![
                    ("youngs_modulus".to_string(), Value::Real(2.05e11)),
                    ("poisson_ratio".to_string(), Value::Real(0.29)),
                ],
            )),
            Ok(None),
            "a StructureInstance with NO loss_factor field is the B8 case: an \
             ElasticMaterial that does not conform to `Damped`. This is THE \
             signal — it must be None, never Some(0.0)"
        );
        // A present loss_factor the dimensionless spec refuses (a String, a
        // PRESSURE Scalar) is a refused input, not a non-conformer:
        // `material_damping_refuses_a_loss_factor_the_spec_refuses` pins it.
        assert_eq!(
            extract_loss_factor(&Value::Undef),
            Ok(None),
            "a non-StructureInstance material value must be None"
        );

        // A hand-built value can carry a negative or non-finite η past the
        // `constraint loss_factor >= 0` on `trait Damped` (that constraint is a
        // CHECK-time gate on the author surface, not a runtime one). The
        // trampoline must not propagate such a value into ζ = η/2, so it is
        // rejected here rather than producing a negative or NaN damping ratio.
        for bad in [-1e-6, -0.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                extract_loss_factor(&material_with(Value::Real(bad))),
                Ok(None),
                "a negative or non-finite η ({bad}) must be rejected — \
                 `trait Damped`'s `constraint loss_factor >= 0` is the \
                 check-time gate, but the trampoline must not propagate a \
                 negative or NaN ζ if a hand-built value slips past it"
            );
        }
    }

    /// Task #6878 (PRD leaf β) step-3: `classify_damping` gains its
    /// `MaterialDamping` arm, and the arm carries the RECURSIVELY-classified
    /// `extra` companion rather than a pre-flattened `(α, β)` pair.
    ///
    /// `MaterialDamping` selects the modal-strain-energy value source for
    /// `Mode.damping_ratio`; its `extra : DampingDescriptor` slot is the
    /// ADDITIVE companion (ζ = ζ_MSE + ζ_extra). Because that slot is
    /// TRAIT-typed it accepts any refinement — including one this trampoline
    /// does not implement, and including a nested `MaterialDamping`. Flattening
    /// it at classification time would reproduce exactly the lossy-view defect
    /// #6875 split this classifier out to fix: the producer could no longer tell
    /// "the author declared no extra damping" from "the author declared an extra
    /// descriptor we silently dropped". So the nested
    /// descriptor is CARRIED, and every sub-case below asserts the carried
    /// classification, never just the outer variant.
    ///
    /// The final arm asserts where the composition ACTUALLY happens: the
    /// classifier carries the descriptor, and `plan_modal_damping` — the seam
    /// `run_modal_analysis` consumes — is what turns it into the
    /// (ζ_material, α, β) triple. Pinning that separates "the classifier
    /// carries, it does not evaluate" from "the new variant accidentally leaked
    /// its MSE term into the Rayleigh coefficients". (It was originally written
    /// against the lossy `extract_damping` view; the #6878 amendment pass
    /// deleted that `#[cfg(test)]` helper and re-targeted the claim here, since
    /// a helper compiled out of the shipped build cannot witness a
    /// shipped-behaviour regression.)
    ///
    /// RED before step-4: `DampingKind::Material` does not exist, so this does
    /// not compile.
    #[test]
    fn classify_damping_material_arm_carries_recursive_extra() {
        /// `MaterialDamping { … }` options value, from the `extra` field list.
        fn material_options(extra: Vec<(String, Value)>) -> Value {
            modal_options(vec![(
                "damping".to_string(),
                struct_instance("MaterialDamping", extra),
            )])
        }

        // (i) `extra` ABSENT. The stdlib declares
        // `param extra : DampingDescriptor = NoDamping()`, so a value that came
        // through the author surface ALWAYS carries a `NoDamping`. This arm is
        // therefore about a hand-built / malformed value, and the chosen mapping
        // is asserted explicitly rather than left to inference: a missing field
        // classifies as `Absent`, exactly as the outer wrapper maps a missing
        // `damping` field. `Absent` and `NoDamping` are both silent and both
        // contribute ζ_extra = 0, so nothing observable rides on which one this
        // is — but the trampoline must not ASSUME a well-formed value, and an
        // arm that silently invented `NoDamping` here would be claiming to have
        // seen a default that was never written.
        match classified(&material_options(vec![])) {
            DampingKind::Material { extra } => assert_eq!(
                *extra,
                DampingKind::Absent,
                "a MaterialDamping with NO `extra` field must classify its \
                 companion as Absent — the trampoline must not assume the \
                 stdlib default was materialized"
            ),
            other => panic!("expected Material, got {other:?}"),
        }

        // (ii) `extra: NoDamping()` — the stdlib default, i.e. what every real
        // author-surface `MaterialDamping()` actually carries.
        match classified(&material_options(vec![(
            "extra".to_string(),
            struct_instance("NoDamping", vec![]),
        )])) {
            DampingKind::Material { extra } => assert_eq!(
                *extra,
                DampingKind::NoDamping,
                "the stdlib `NoDamping()` default must classify as NoDamping \
                 inside the Material arm"
            ),
            other => panic!("expected Material, got {other:?}"),
        }

        // (iii) `extra: RayleighDamping(α, β)` — the composition case B7 pins
        // at the author surface. The coefficients must survive classification
        // intact, because the producer calls `rayleigh_damping_ratio` on them
        // verbatim.
        match classified(&material_options(vec![(
            "extra".to_string(),
            rayleigh_damping(0.5, 1e-6),
        )])) {
            DampingKind::Material { extra } => assert_eq!(
                *extra,
                DampingKind::Rayleigh {
                    alpha: 0.5,
                    beta: 1e-6
                },
                "a RayleighDamping in `extra` position must classify through \
                 the SAME discriminator as one in top-level position, carrying \
                 its (α, β) — the recursion is what guarantees that"
            ),
            other => panic!("expected Material, got {other:?}"),
        }

        // (iv) `extra: <a refinement this trampoline does not implement>`. The
        // nested descriptor is carried, never flattened away: its runtime
        // type_name is what step-12's `W_ModalDampingUnsupportedExtra` names.
        match classified(&material_options(vec![(
            "extra".to_string(),
            struct_instance("HystereticDamping", vec![]),
        )])) {
            DampingKind::Material { extra } => assert_eq!(
                *extra,
                DampingKind::Unsupported("HystereticDamping".to_string()),
                "an unimplemented descriptor in `extra` position must be \
                 CARRIED as Unsupported(type_name), not flattened to \
                 NoDamping — otherwise the producer cannot tell a declared-and- \
                 dropped companion from an absent one (INV-SF-3)"
            ),
            other => panic!("expected Material, got {other:?}"),
        }

        // The classifier CARRIES; `plan_modal_damping` COMPOSES. The MSE term
        // reaches `Mode.damping_ratio` as the plan's `zeta_material` — a
        // separate channel from (α, β), which carry the `extra` companion's
        // coefficients verbatim. The two must not be conflated: an edit that
        // folded η/2 into `alpha` would still give the right ζ at one ω and the
        // wrong ζ at every other, since only the Rayleigh half scales with ω.
        let (plan, diagnostics) = plan_modal_damping(
            &material_options(vec![("extra".to_string(), rayleigh_damping(0.5, 1e-6))]),
            &damped_material(0.0006),
        )
        .expect("a MaterialDamping over a conforming Damped material must plan");
        assert_eq!(
            plan,
            ModalDampingPlan {
                zeta_material: 0.0003,
                alpha: 0.5,
                beta: 1e-6,
            },
            "MaterialDamping must compose as η/2 in `zeta_material` PLUS the \
             `extra` companion's (α, β) — carried on separate channels, never \
             flattened into one pair"
        );
        assert!(
            diagnostics.is_empty(),
            "a Rayleigh `extra` is fully honoured, so the plan must be silent; \
             got {diagnostics:?}"
        );
    }


    /// Task 6663: `build_dirichlet_bcs` realizes each named face independently
    /// and KIND-AWARELY. Four cases over `build_beam_mesh` node coordinates:
    ///
    ///   (i)   two `PinnedSupport`s on x_min+x_max → pin-pin (some end-face node
    ///         has ONLY its Z DOF constrained);
    ///   (ii)  two `FixedSupport`s on x_min+x_max → clamped-clamped (EVERY node
    ///         of BOTH end faces has all three DOFs, and NO end-face node is
    ///         Z-only) — the defect this task fixes: this input used to return
    ///         the bit-identical pin-pin set;
    ///   (iii) one `FixedSupport` on x_min → the cantilever, unchanged;
    ///   (iv)  `[FixedSupport on x_min, PinnedSupport on x_max]` → a genuine
    ///         propped cantilever (x_min fully clamped, x_max a simple support:
    ///         Z on every node, no X, and Y only at its neutral-axis node).
    ///
    /// Supersedes `build_dirichlet_bcs_selects_pin_pin_vs_clamp`, which fed two
    /// `fixed_support(...)` and asserted the pin-pin set — i.e. PINNED THE DEFECT.
    #[test]
    fn build_dirichlet_bcs_discriminates_support_kind() {
        let f = BcFixture::new();
        let (on_x_min, on_x_max, on_end) = (
            |n: usize| f.on_x_min(n),
            |n: usize| f.on_x_max(n),
            |n: usize| f.on_end(n),
        );
        let dof_set = |supports: Vec<Value>| f.dof_set(supports);

        // (i) Two PINNED supports naming both end faces → pin-pin: some end-face
        //     node has ONLY its Z DOF constrained (X and Y free) — impossible
        //     under a full clamp, which constrains all three.
        let pin_pin = dof_set(vec![pinned_support("x_min"), pinned_support("x_max")]);
        assert!(
            (0..f.n_nodes()).any(|n| on_end(n) && z_only(&pin_pin, n)),
            "pin-pin must leave an end-face node with only Z constrained",
        );

        // (ii) Two FIXED supports naming both end faces → clamped-clamped: every
        //      node of BOTH end faces carries all three DOFs, and NO end-face
        //      node is Z-only. Before task 6663 this input returned the pin-pin
        //      set above verbatim (measured: an identical 391.049 Hz).
        let fix_fix = dof_set(vec![fixed_support("x_min"), fixed_support("x_max")]);
        assert!(
            (0..f.n_nodes())
                .filter(|&n| on_end(n))
                .all(|n| clamped(&fix_fix, n)),
            "two FixedSupports must clamp all three DOFs on every node of BOTH end faces",
        );
        assert!(
            !(0..f.n_nodes()).any(|n| on_end(n) && z_only(&fix_fix, n)),
            "two FixedSupports must NOT degrade to the pin-pin realization \
             (no end-face node may be Z-only)",
        );

        // (iii) One FixedSupport on x_min → the cantilever: every x_min node
        //       fully clamped, no x_max node touched. Unchanged by task 6663.
        let cantilever = dof_set(vec![fixed_support("x_min")]);
        assert!(
            (0..f.n_nodes())
                .filter(|&n| on_x_min(n))
                .all(|n| clamped(&cantilever, n)),
            "clamp realization must constrain all three DOFs on every x_min node",
        );
        assert!(
            !(0..f.n_nodes())
                .filter(|&n| on_x_max(n) && !on_x_min(n))
                .any(|n| (0..3).any(|a| cantilever.contains(&(3 * n + a)))),
            "a lone x_min support must leave the x_max face entirely free",
        );

        // (iv) Mixed [Fixed(x_min), Pinned(x_max)] → a genuine propped
        //      cantilever: x_min fully clamped, x_max a simple support that
        //      restrains Y at its neutral-axis node (a laterally free x_max
        //      would make the fundamental a lateral clamped-free cantilever).
        let propped = dof_set(vec![fixed_support("x_min"), pinned_support("x_max")]);
        assert!(
            (0..f.n_nodes())
                .filter(|&n| on_x_min(n))
                .all(|n| clamped(&propped, n)),
            "propped cantilever must fully clamp every x_min node",
        );
        let x_max_nodes: Vec<usize> = (0..f.n_nodes())
            .filter(|&n| on_x_max(n) && !on_x_min(n))
            .collect();
        assert_simple_support(
            &propped,
            &x_max_nodes,
            f.node_at([f.length, 0.0, f.height / 2.0]),
            "propped cantilever, pinned x_max",
        );
    }

    /// Amendment (review suggestion 1): the pin-pin special case must never
    /// DISCARD a support that names some other face.
    ///
    /// `[Pinned(x_min), Pinned(x_max), Fixed(y_min)]` satisfies the special
    /// case's predicate (both end faces named, every end-face support pinned),
    /// and the first cut of the task-6663 fix returned
    /// `simply_supported_pin_pin_bcs(...)` wholesale from that branch — silently
    /// throwing the `y_min` clamp away with no diagnostic, for a beam that is
    /// pinned at both ends AND clamped on a side face. That is the same
    /// silent-wrong-answer class as the original defect, only reached through
    /// the `PinnedSupport` spelling instead of the `FixedSupport` one.
    ///
    /// Every face, the two ends included, is realized per-face and the special
    /// case only ADDS one axial anchor, so no branch can discard anything.
    /// Asserted as: the
    /// three-support set is a strict SUPERSET of the plain pin-pin set (so the
    /// simply-supported realization is bit-preserved — no anchor moved, nothing
    /// dropped) that additionally clamps all three DOFs on every `y_min` node.
    #[test]
    fn build_dirichlet_bcs_pin_pin_special_case_does_not_discard_other_faces() {
        let f = BcFixture::new();
        let (on_y_min, on_end) = (|n: usize| f.on_y_min(n), |n: usize| f.on_end(n));
        let dof_set = |supports: Vec<Value>| f.dof_set(supports);

        let pin_pin = dof_set(vec![pinned_support("x_min"), pinned_support("x_max")]);
        let pin_pin_plus_side = dof_set(vec![
            pinned_support("x_min"),
            pinned_support("x_max"),
            fixed_support("y_min"),
        ]);

        // Fixture sanity: the y_min face exists and is not already fully covered
        // by the pin-pin set, so "superset" below is a real signal.
        assert!(
            (0..f.n_nodes()).any(on_y_min),
            "fixture must have y_min face nodes",
        );

        // (1) Nothing from the simply-supported realization is lost or moved.
        assert!(
            pin_pin.is_subset(&pin_pin_plus_side),
            "adding a third support must not perturb the simply-supported \
             realization; missing DOFs: {:?}",
            pin_pin.difference(&pin_pin_plus_side).collect::<Vec<_>>(),
        );

        // (2) The third support is actually realized: every y_min node is fully
        //     clamped. Pre-amendment this set was bit-identical to `pin_pin`.
        assert!(
            (0..f.n_nodes())
                .filter(|&n| on_y_min(n))
                .all(|n| clamped(&pin_pin_plus_side, n)),
            "the FixedSupport on y_min must clamp all three DOFs on every \
             y_min node — the pin-pin special case must not discard it",
        );
        assert!(
            pin_pin_plus_side.len() > pin_pin.len(),
            "the three-support set must be strictly larger than the pin-pin set \
             ({} vs {}) — an equal size means the y_min clamp was dropped",
            pin_pin_plus_side.len(),
            pin_pin.len(),
        );

        // (3) The end faces still read as simple supports, not clamps: some
        //     end-face node off y_min keeps X and Y free.
        assert!(
            (0..f.n_nodes())
                .any(|n| on_end(n) && !on_y_min(n) && z_only(&pin_pin_plus_side, n)),
            "the end faces must stay simply supported (some off-y_min end-face \
             node with only Z constrained)",
        );
    }

    /// Amendment (review suggestion 2): a `PinnedSupport` realizes as a simple
    /// support — a transverse (Z) pin across the face plus one lateral (Y)
    /// anchor at its neutral-axis node — ONLY where the
    /// simply-supported BEAM idealization applies: a beam-axis end face of a
    /// model that carries another support. Everywhere else it clamps, matching
    /// `PinnedOnTetEquivalentToFixed`
    /// (`reify-solver-elastic/src/shell_boundary.rs`) and the static path.
    ///
    /// Two configurations regress into ≈ 0 Hz mechanisms under an
    /// unconditional simple-support rule, and both are pinned here:
    ///
    ///   (i)  `[Pinned("x_min")]` — a LONE support, whose Z-only realization
    ///        leaves four rigid-body modes. Pre-6663 this returned the
    ///        cantilever answer; the amendment restores that, so the set is
    ///        asserted EQUAL to `[Fixed("x_min")]`'s.
    ///   (ii) `[Pinned("y_min"), Pinned("y_max")]` — neither face is a beam end,
    ///        so Z-pinning both leaves the beam free to slide axially. Both
    ///        faces clamp instead.
    ///
    /// Case (iii), added by review suggestion 4, is the other side: the beam-end
    /// pin that DOES realize as a simple support, in the one shape the
    /// no-mechanism argument depends on rather than merely illustrates —
    /// `[Pinned("x_min"), Fixed("y_min")]`, where the second face is a non-end
    /// face and must therefore be a FULL clamp for the model to be well posed.
    /// Case (iv), `[Pinned("x_min"), Fixed("y_max")]`, is the same shape with
    /// the lateral anchor OFF the clamped side face, so the anchor itself is
    /// visible in the x_min set.
    ///
    /// The propped case `[Fixed("x_min"), Pinned("x_max")]` (covered by
    /// `build_dirichlet_bcs_discriminates_support_kind` case (iv)) is the
    /// counterexample that keeps this scoping from collapsing into "Pinned
    /// always clamps": there, x_max IS a simple support.
    #[test]
    fn build_dirichlet_bcs_pins_transversely_only_on_a_supported_beam_end() {
        let f = BcFixture::new();
        let dof_set = |supports: Vec<Value>| f.dof_set(supports);

        // (i) A lone PinnedSupport is the model's only restraint, so it must
        //     fully clamp — bit-identical to the FixedSupport spelling, i.e.
        //     the pre-6663 cantilever answer rather than a 4-mode mechanism.
        assert_eq!(
            dof_set(vec![pinned_support("x_min")]),
            dof_set(vec![fixed_support("x_min")]),
            "a LONE PinnedSupport must clamp its face (PinnedOnTetEquivalentToFixed), \
             not degrade the model to a lone simple-support mechanism",
        );

        // (ii) Non-beam-axis pinned faces clamp too: Z-pinning y_min + y_max
        //      would leave the beam free to slide along its own axis.
        let side_pins = dof_set(vec![pinned_support("y_min"), pinned_support("y_max")]);
        let side_clamps = dof_set(vec![fixed_support("y_min"), fixed_support("y_max")]);
        assert_eq!(
            side_pins, side_clamps,
            "PinnedSupports on non-beam-axis faces must clamp all three DOFs",
        );
        assert!(
            (0..f.n_nodes())
                .filter(|&n| f.on_y_min(n))
                .all(|n| clamped(&side_pins, n)),
            "every y_min node must carry all three DOFs",
        );

        // (iii) Amendment (review suggestion 4): `[Pinned("x_min"),
        //       Fixed("y_min")]` — the third and last shape that can reach
        //       `PinTransverse`, and the ONE the no-mechanism argument rests
        //       entirely on. `build_dirichlet_bcs`'s body comment enumerates
        //       three: the pin-pin special case (covered by
        //       `build_dirichlet_bcs_discriminates_support_kind` case (i)), the
        //       propped cantilever (case (iv)) and "an end pin plus a non-end
        //       face, which always clamps" — this one, previously untested.
        //
        //       Both halves must hold TOGETHER. x_min being a simple support
        //       (transverse pin plus one lateral anchor) is only well posed
        //       because y_min removes the remaining rigid-body modes; an edit to
        //       `face_realization` that made a non-end `Fixed` face anything
        //       less than a full clamp would leave the model a mechanism whose
        //       ≈ 0 Hz modes come back under a mere Warning, with nothing else
        //       in this module red.
        let end_pin_plus_side = dof_set(vec![pinned_support("x_min"), fixed_support("y_min")]);
        let off_y_min_x_min: Vec<usize> = (0..f.n_nodes())
            .filter(|&n| f.on_x_min(n) && !f.on_y_min(n))
            .collect();
        assert!(
            !off_y_min_x_min.is_empty(),
            "the fixture must have x_min nodes off the y_min edge for this case to say anything",
        );
        // The x_min lateral anchor (0, 0, h/2) lies ON the y_min edge, which is
        // fully clamped — that, not an absent anchor, is why every x_min node
        // OFF y_min reads Z-only below.
        let x_min_anchor = f.node_at([0.0, 0.0, f.height / 2.0]);
        assert!(
            f.on_y_min(x_min_anchor),
            "the x_min neutral-axis anchor must sit on the clamped y_min edge for the \
             Z-only assertion below to hold",
        );
        assert!(
            off_y_min_x_min
                .iter()
                .all(|&n| z_only(&end_pin_plus_side, n)),
            "every x_min node off y_min must be transverse-only (Z): a beam-end PinnedSupport \
             in a model naming a second distinct face is the simply-supported idealization",
        );
        assert!(
            (0..f.n_nodes())
                .filter(|&n| f.on_y_min(n))
                .all(|n| clamped(&end_pin_plus_side, n)),
            "every y_min node must be FULLY clamped — that is the only thing removing the \
             rigid-body modes the simply-supported x_min end leaves behind",
        );

        // (iv) The same shape with the lateral anchor OFF the named
        //      side face, so the anchor is visible in the x_min set itself.
        let end_pin_plus_far_side = dof_set(vec![pinned_support("x_min"), fixed_support("y_max")]);
        let off_y_max_x_min: Vec<usize> = (0..f.n_nodes())
            .filter(|&n| f.on_x_min(n) && !f.on_y_max(n))
            .collect();
        assert_simple_support(
            &end_pin_plus_far_side,
            &off_y_max_x_min,
            x_min_anchor,
            "[Pinned(x_min), Fixed(y_max)], x_min off y_max",
        );
    }

    /// `PinnedSupport` means ONE thing on a beam end, whatever the other end
    /// carries, and the pin-pin special case adds ONLY the axial anchor on top
    /// of it. A pinned end laterally restrained in one configuration but FREE
    /// in another would be two different supports under one name.
    ///
    ///   (a) The pinned x_max face realizes identically in pin-pin and propped.
    ///   (b) The pinned x_min face realizes identically in pin-pin and in the
    ///       mirrored propped cantilever, except for EXACTLY one DOF: the axial
    ///       (X) anchor at its neutral-axis node.
    ///   (c) The Dirichlet sets form a strict chain pin_pin ⊊ propped ⊊ fix_fix.
    ///       K and M are identical across the three solves (only the BCs
    ///       differ), so by Courant–Fischer every raw eigenvalue is ordered
    ///       λ_k(pin_pin) ≤ λ_k(propped) ≤ λ_k(fix_fix) — the basis of the e2e
    ///       raw-frequency ordering signal in `modal_analysis_e2e.rs`.
    #[test]
    fn build_dirichlet_bcs_realizes_a_pinned_beam_end_identically_in_every_configuration() {
        let f = BcFixture::new();
        let restrict = |set: &HashSet<usize>, on_face: &dyn Fn(usize) -> bool| -> HashSet<usize> {
            set.iter().copied().filter(|&d| on_face(d / 3)).collect()
        };
        let on_x_min = |n: usize| f.on_x_min(n);
        let on_x_max = |n: usize| f.on_x_max(n);

        let pin_pin = f.dof_set(vec![pinned_support("x_min"), pinned_support("x_max")]);
        let propped = f.dof_set(vec![fixed_support("x_min"), pinned_support("x_max")]);
        let mirrored = f.dof_set(vec![pinned_support("x_min"), fixed_support("x_max")]);
        let fix_fix = f.dof_set(vec![fixed_support("x_min"), fixed_support("x_max")]);

        // (a) The pinned x_max end: pin-pin and propped agree exactly.
        assert_eq!(
            restrict(&pin_pin, &on_x_max),
            restrict(&propped, &on_x_max),
            "a pinned x_max must realize identically whether x_min is pinned or fixed",
        );

        // (b) The pinned x_min end: pin-pin adds exactly the axial anchor.
        let axial_anchor = 3 * f.node_at([0.0, 0.0, f.height / 2.0]);
        let mut mirrored_plus_axial = restrict(&mirrored, &on_x_min);
        assert!(
            mirrored_plus_axial.insert(axial_anchor),
            "the mirrored propped cantilever must not already carry the pin-pin axial anchor",
        );
        assert_eq!(
            restrict(&pin_pin, &on_x_min),
            mirrored_plus_axial,
            "a pinned x_min must realize identically in pin-pin and the mirrored propped \
             cantilever, except for the ONE axial (X) anchor the pin-pin special case adds",
        );

        // (c) Strict superset chain.
        assert!(
            pin_pin.is_subset(&propped) && pin_pin.len() < propped.len(),
            "pin_pin must be a STRICT subset of propped; pin-pin DOFs missing from propped: {:?}",
            pin_pin.difference(&propped).collect::<Vec<_>>(),
        );
        assert!(
            propped.is_subset(&fix_fix) && propped.len() < fix_fix.len(),
            "propped must be a STRICT subset of fix_fix; propped DOFs missing from fix_fix: {:?}",
            propped.difference(&fix_fix).collect::<Vec<_>>(),
        );
    }

    /// Amendment (review suggestion 1): the context-dependent `PinnedSupport`
    /// realization must be VISIBLE, in both directions.
    ///
    /// [`face_realization`] decides what a pinned beam end constrains from
    /// whether the model's supports name another distinct recognized face, so
    /// naming or un-naming an unrelated support elsewhere on the body
    /// re-realizes a face the author never edited. The DOF sets asserted
    /// throughout this module pin that the decision is CORRECT; this pins that
    /// it is REPORTED, so the author's only observable is not a frequency that
    /// moved.
    ///
    /// Three realizations, three messages, and the pairing is what matters: the
    /// same declaration, a `PinnedSupport` on x_min, reports "clamps all 3
    /// translational DOFs" alone and a "transverse (Z) pin" plus a "lateral (Y)"
    /// anchor once a second face is named — and all three notes name that same
    /// simple-support realization. `FixedSupport` stays silent (its
    /// realization is unconditional).
    #[test]
    fn build_dirichlet_bcs_reports_context_dependent_pinned_realization() {
        let f = BcFixture::new();
        let notes = |supports: Vec<Value>| f.realization_notes(supports);

        // (a) The flip's CLAMP side: a lone pinned beam end.
        let lone = notes(vec![pinned_support("x_min")]);
        assert_eq!(
            lone.len(),
            1,
            "a lone pinned beam end must report exactly one realization note; got {lone:?}",
        );
        assert!(
            lone[0].starts_with("I_ModalPinnedFaceRealization:")
                && lone[0].contains("x_min")
                && lone[0].contains("clamps all 3 translational DOFs"),
            "the lone-face note must say the pin CLAMPED, and name the face: {:?}",
            lone[0],
        );
        assert!(
            lone[0].contains("lateral (Y)"),
            "the lone-face note's forward clause must name the FULL realization a second face \
             would produce — the same simple support (b) reports, lateral anchor included: {:?}",
            lone[0],
        );

        // (b) The flip's PIN side — the same declaration, one unrelated support
        //     added on a face that is never mentioned again. This is the
        //     silent-reinterpretation the note exists to make legible.
        let flipped = notes(vec![pinned_support("x_min"), fixed_support("y_min")]);
        assert_eq!(
            flipped.len(),
            1,
            "only the PINNED face is explained; FixedSupport clamps unconditionally and needs \
             no note. got {flipped:?}",
        );
        assert!(
            flipped[0].contains("x_min")
                && flipped[0].contains("transverse (Z) pin")
                && flipped[0].contains("lateral (Y)"),
            "adding an unrelated support must report x_min as a simple support — a transverse \
             (Z) pin AND its lateral (Y) anchor, the DOFs actually realized: {:?}",
            flipped[0],
        );
        assert!(
            flipped[0].contains("y_min"),
            "the transverse-pin note must name the SPECIFIC other face that triggered the \
             realization (review suggestion 4) — not merely assert one exists, leaving the \
             author to map that back onto their own declaration: {:?}",
            flipped[0],
        );
        assert_ne!(
            lone[0], flipped[0],
            "the two realizations of the SAME declaration must not report identically — that \
             is the whole point of the note",
        );

        // Amendment (review suggestion 1, optional cross-check): the note and
        // the DOFs it describes must agree, because both are now read off the
        // SAME `FaceCompany` rather than two separate derivations.
        let flipped_dofs = f.dof_set(vec![pinned_support("x_min"), fixed_support("y_min")]);
        assert!(
            (0..f.n_nodes())
                .filter(|&n| f.on_x_min(n) && !f.on_y_min(n))
                .all(|n| z_only(&flipped_dofs, n)),
            "the model whose note says 'transverse (Z) pin' must be the model whose x_min \
             DOF set is actually Z-only off the clamped y_min edge (where its lateral anchor \
             sits)",
        );

        // (c) The pin-pin special case names both ends, and says the ONE axial
        //     anchor it adds is what keeps it well posed; each end's lateral
        //     anchor belongs to the per-face realization.
        let pin_pin = notes(vec![pinned_support("x_min"), pinned_support("x_max")]);
        assert_eq!(
            pin_pin.len(),
            2,
            "both pinned end faces must be explained; got {pin_pin:?}",
        );
        assert!(
            pin_pin.iter().any(|m| m.contains("x_min"))
                && pin_pin.iter().any(|m| m.contains("x_max"))
                && pin_pin.iter().all(|m| m.contains("axial (X) anchor")),
            "the simply-supported notes must name both faces and the axial anchor: {pin_pin:?}",
        );

        // (d) Silence where there is nothing context-dependent to explain: an
        //     all-Fixed model, and a pinned NON-end face (which always clamps).
        assert!(
            notes(vec![fixed_support("x_min"), fixed_support("x_max")]).is_empty(),
            "FixedSupport realizations are unconditional and must emit no notes",
        );
        assert!(
            notes(vec![pinned_support("y_min"), pinned_support("y_max")]).is_empty(),
            "a PinnedSupport on a non-beam-axis face always clamps — no company-dependence, \
             so no note",
        );

        // (e) One note per distinct FACE, not per support — the same `face_bound`
        //     predicate the realization decision itself reads, so the message
        //     can never disagree with the decision it describes.
        let duplicated = notes(vec![pinned_support("x_min"), pinned_support("x_min")]);
        assert_eq!(
            duplicated.len(),
            1,
            "a duplicated support names ONE face and must produce ONE note; got {duplicated:?}",
        );
        assert_eq!(
            duplicated[0], lone[0],
            "a duplicated support is still a lone face, so it must report the CLAMP realization \
             — matching `build_dirichlet_bcs_ignores_duplicate_face_targets`",
        );
    }

    /// Amendment (review suggestion 3): a support that names NO recognized face
    /// must not vote on another face's realization.
    ///
    /// `support_targets` collects every `StructureInstance` carrying a
    /// Named-leaf `target`, including any typo'd or static-path name
    /// (`"root"`). Before this amendment `build_dirichlet_bcs` counted those
    /// into `n_supports`, so `[Pinned("x_min"), Fixed("")]` (then the stdlib's
    /// empty String default) reached `face_realization` as a
    /// TWO-support model and flipped x_min from a full clamp (a well-posed
    /// cantilever, the pre-6663 answer) to a transverse-only Z pin — four
    /// surviving rigid-body modes, reported under a mere Warning. That vote
    /// now runs through [`face_company`]/[`face_bound`], the same predicate
    /// `per_face_bcs` selects nodes with, so a support that can contribute no
    /// DOF cannot reinterpret one either.
    ///
    /// Sibling exclusion, added later by review suggestion 1: face identity is
    /// resolved by [`face_bound`], not by spelling, so a support DUPLICATING a
    /// face already named is excluded on the same principle — it contributes
    /// no NEW face to vote with. See
    /// [`build_dirichlet_bcs_ignores_duplicate_face_targets`]. Between the two,
    /// `PinTransverse` is unreachable for any singly-supported model.
    ///
    /// Asserted as set EQUALITY against the lone-`Fixed("x_min")` spelling —
    /// the strongest available statement, since the extra support contributes
    /// nothing and must therefore change nothing.
    #[test]
    fn build_dirichlet_bcs_ignores_supports_that_name_no_face() {
        let f = BcFixture::new();
        let dof_set = |supports: Vec<Value>| f.dof_set(supports);

        let cantilever = dof_set(vec![fixed_support("x_min")]);
        assert!(
            !cantilever.is_empty(),
            "the reference cantilever clamp must constrain something",
        );

        // A typo / a static-path selector name that means nothing to the modal
        // coordinate selector.
        assert_eq!(
            dof_set(vec![pinned_support("x_min"), fixed_support("root")]),
            cantilever,
            "a support whose target names no recognized face must not change another \
             face's realization",
        );

        // Symmetric guard on the pinned spelling of the non-selecting support,
        // so the rule is about the TARGET, not about the kind that carries it.
        assert_eq!(
            dof_set(vec![pinned_support("x_min"), pinned_support("nope")]),
            cantilever,
            "the exclusion is a property of the unrecognized target, not of the support kind",
        );

        // And the counterexample that keeps this from collapsing into "Pinned
        // always clamps": a second support that DOES name a face still counts.
        assert_ne!(
            dof_set(vec![pinned_support("x_min"), fixed_support("x_max")]),
            cantilever,
            "a second support that names a RECOGNIZED face must still count toward the \
             transverse-pin scoping",
        );
    }

    /// Amendment (review suggestion 1): a support DUPLICATING a face another
    /// support already names must not vote on that face's realization either.
    ///
    /// `[PinnedSupport on x_min, PinnedSupport on x_min]` is the ordinary
    /// copy-paste authoring error, and it is the LAST input that could reach
    /// [`FaceRealization::PinTransverse`] as a mechanism. The count in
    /// [`build_dirichlet_bcs`] used to be over SUPPORTS, so the duplicate read as
    /// a two-support model and flipped x_min from a full clamp to a Z-only pin —
    /// a well-posed cantilever silently becoming a 4-rigid-body-mode mechanism
    /// whose ≈ 0 Hz modes come back under a mere `W_ModalRigidBodyMode` Warning.
    /// Resolving faces by their bound (via [`face_bound`], which identifies a
    /// face by the coordinate bound it selects rather than by its spelling)
    /// collapses the duplicate back to one face and restores the pre-6663 clamp.
    ///
    /// Asserted as set EQUALITY against the lone-`Fixed("x_min")` cantilever, the
    /// same shape [`build_dirichlet_bcs_ignores_supports_that_name_no_face`] uses
    /// for its sibling exclusion: the second support contributes no NEW face, so
    /// it must change nothing.
    ///
    /// With this and the no-face exclusion in place, `PinTransverse` is
    /// reachable only from a beam end plus a second DISTINCT face — always the
    /// pin-pin special case, a propped cantilever, or an end pin beside a
    /// fully-clamped non-end face. None of those is a mechanism, which is why
    /// the mechanism fixtures in this module now build their singular BC sets by
    /// hand rather than through the DSL.
    #[test]
    fn build_dirichlet_bcs_ignores_duplicate_face_targets() {
        let f = BcFixture::new();
        let dof_set = |supports: Vec<Value>| f.dof_set(supports);

        let cantilever = dof_set(vec![fixed_support("x_min")]);
        assert!(
            !cantilever.is_empty(),
            "the reference cantilever clamp must constrain something",
        );

        assert_eq!(
            dof_set(vec![pinned_support("x_min"), pinned_support("x_min")]),
            cantilever,
            "two PinnedSupports naming the SAME face name one face, so the model is \
             still singly supported and must CLAMP — not degrade to a lone \
             simple-support mechanism",
        );

        // Same face, mixed spellings: `Fixed` clamps unconditionally, so this
        // pins that the collapse is about face IDENTITY (via `face_bound`) and
        // not about the pair of supports happening to be identical.
        assert_eq!(
            dof_set(vec![pinned_support("x_min"), fixed_support("x_min")]),
            cantilever,
            "a Pinned and a Fixed support naming the same face still name ONE face",
        );

        // Every duplicate node of the face is fully clamped, stated directly
        // rather than only through the set equality above.
        let dup = dof_set(vec![pinned_support("x_min"), pinned_support("x_min")]);
        assert!(
            (0..f.n_nodes())
                .filter(|&n| f.on_x_min(n))
                .all(|n| clamped(&dup, n)),
            "every x_min node must carry all three DOFs under the duplicated support",
        );
        assert!(
            !(0..f.n_nodes()).any(|n| f.on_x_min(n) && z_only(&dup, n)),
            "no x_min node may be Z-only — that is the mechanism this closes",
        );
    }

    /// Task 6980 (concern 1): the realization decision is face-LOCAL — it
    /// reads only whether THIS face has company, never a model-wide tally.
    /// This is invisible through `build_dirichlet_bcs` (see
    /// `face_company_identifies_faces_by_bound` for why), so it is pinned
    /// directly against [`face_realization`]'s full decision table.
    ///
    /// The `WithAnotherFace` payload (review suggestion 4) is irrelevant to
    /// this decision — `face_realization` only matches the variant, never the
    /// face it names — so every case below reuses the same placeholder value.
    #[test]
    fn face_realization_decides_from_its_own_faces_company() {
        let with_another = FaceCompany::WithAnotherFace("y_min".to_string());
        assert_eq!(
            face_realization(DeclaredSupport::Pinned, "x_min", &FaceCompany::Alone),
            FaceRealization::ClampAllDofs,
            "a lone pinned beam end must clamp — a simple support alone is a mechanism",
        );
        assert_eq!(
            face_realization(DeclaredSupport::Pinned, "x_min", &with_another),
            FaceRealization::PinTransverse,
            "a pinned beam end WITH another recognized face must pin transversely",
        );
        assert_eq!(
            face_realization(DeclaredSupport::Pinned, "y_min", &with_another),
            FaceRealization::ClampAllDofs,
            "a non-beam-axis face clamps regardless of company — only a beam-axis end face \
             is ever eligible for a simple support",
        );
        assert_eq!(
            face_realization(DeclaredSupport::Fixed, "x_min", &FaceCompany::Alone),
            FaceRealization::ClampAllDofs,
            "FixedSupport clamps unconditionally when alone",
        );
        assert_eq!(
            face_realization(DeclaredSupport::Fixed, "x_min", &with_another),
            FaceRealization::ClampAllDofs,
            "FixedSupport clamps unconditionally WithAnotherFace too — the kind, not the \
             company, decides for Fixed",
        );
    }

    /// Task 6980 (concern 1), narrowed by review suggestion 3: pins
    /// `face_company` directly against every input shape its two call sites
    /// can actually produce — `target` is always one of `targets` there (see
    /// the precondition on [`face_company`]'s own doc).
    ///
    /// An earlier version of this test also asserted
    /// `face_company("x_min", &[fixed_target("y_min")])` — i.e. asked about a
    /// target that names no support of its own — as "the" proof that the
    /// decision is face-local rather than a model-wide tally. Review
    /// suggestion 3 pointed out that input violates the precondition above:
    /// neither call site can construct it, so it discriminated between two
    /// IMPLEMENTATIONS no caller can tell apart, not between two BEHAVIORS.
    /// Dropped rather than kept as a documented precondition violation — the
    /// cases below already cover everything a real `targets` list can put in
    /// front of this function.
    #[test]
    fn face_company_identifies_faces_by_bound() {
        let pinned_target = |t: &str| (DeclaredSupport::Pinned, t.to_string());
        let fixed_target = |t: &str| (DeclaredSupport::Fixed, t.to_string());

        assert_eq!(
            face_company("x_min", &[pinned_target("x_min")]),
            FaceCompany::Alone,
            "a lone support names no face OTHER than its own",
        );
        assert_eq!(
            face_company("x_min", &[pinned_target("x_min"), pinned_target("x_min")]),
            FaceCompany::Alone,
            "a duplicate names no face OTHER than the target's own — the ordinary \
             copy-paste error must not flip a cantilever into a mechanism",
        );
        assert_eq!(
            face_company("x_min", &[pinned_target("x_min"), fixed_target("")]),
            FaceCompany::Alone,
            "an unrecognized/empty target names no face at all and cannot vote",
        );
        assert_eq!(
            face_company("x_min", &[pinned_target("x_min"), fixed_target("y_min")]),
            FaceCompany::WithAnotherFace("y_min".to_string()),
            "y_min is a distinct recognized face from x_min's own, and the company names it",
        );
        assert_eq!(
            face_company("y_min", &[pinned_target("x_min"), fixed_target("y_min")]),
            FaceCompany::WithAnotherFace("x_min".to_string()),
            "the same list, decided for the OTHER target: x_min is company for y_min too",
        );
    }

    /// Task 6663: the per-face realization must emit each DOF at most once.
    ///
    /// A corner node shared by two named faces is visited once per face, so the
    /// un-deduped union emits several `DirichletBc`s for the same `dof`. That is
    /// harmless for the modal solve (`solve_modal_core`'s `is_constrained` map is
    /// idempotent) but the same shape debug-PANICS in
    /// `reify-solver-elastic/src/boundary/dirichlet.rs:175-188`
    /// ("duplicate DirichletBc dof"), so the emitted vector must be unique.
    #[test]
    fn build_dirichlet_bcs_emits_no_duplicate_dofs() {
        let f = BcFixture::new();

        // x_min and y_min share an entire edge of nodes, so the un-deduped
        // union emits those nodes' DOFs twice. This test reads the RAW
        // `Vec<DirichletBc>` rather than [`BcFixture::dof_set`], because a
        // `HashSet` of dofs is exactly what would hide the duplicates.
        let opts = modal_options(vec![(
            "boundary_conditions".to_string(),
            Value::List(vec![fixed_support("x_min"), fixed_support("y_min")]),
        )]);
        let bcs = build_dirichlet_bcs(&opts, &f.mesh.nodes, f.length, f.width, f.height).bcs;

        let mut seen = HashSet::new();
        let dups: Vec<usize> = bcs
            .iter()
            .filter(|b| !seen.insert(b.dof))
            .map(|b| b.dof)
            .collect();
        assert!(
            dups.is_empty(),
            "build_dirichlet_bcs emitted {} duplicate dof(s) out of {} constraints \
             for a face set sharing corner nodes: {:?}",
            dups.len(),
            bcs.len(),
            dups,
        );
    }

    /// Characterization guard: `[Pinned(x_min), Pinned(x_max)]` realizes Z on
    /// every end-face node plus exactly three neutral-axis anchors — X and Y at
    /// the x_min node, Y at the x_max node — the set that yields the
    /// simply-supported `(nπ)²` family rather than fixed-fixed. Asserted as
    /// EXACT set equality, so the pin-pin Dirichlet set every simply-supported
    /// consumer relies on — composed from the per-face realization plus
    /// [`pin_pin_axial_anchor`] — is pinned bit-for-bit.
    #[test]
    fn build_dirichlet_bcs_pin_pin_places_minimal_anchors() {
        let f = BcFixture::new();
        let root = f.node_at([0.0, 0.0, f.height / 2.0]);
        let tip = f.node_at([f.length, 0.0, f.height / 2.0]);

        let mut expected: HashSet<usize> = (0..f.n_nodes())
            .filter(|&n| f.on_end(n))
            .map(|n| 3 * n + 2)
            .collect();
        expected.extend([3 * root, 3 * root + 1, 3 * tip + 1]);

        assert_eq!(
            f.dof_set(vec![pinned_support("x_min"), pinned_support("x_max")]),
            expected,
            "pin-pin must be Z on every end-face node plus X@root, Y@root and Y@tip at the \
             end-face neutral-axis nodes — nothing more, nothing less",
        );
    }

    /// step-1 (RED → GREEN in step-2): a NaN node coordinate must not win the
    /// `min_by` pick. Node 0's distance² to `target` is NaN (poisoned by its
    /// NaN x-coordinate); the true finite nearest is node 2 (dist² = 0.0 vs.
    /// node 1's dist² = 16.0). Before the `total_cmp` swap,
    /// `partial_cmp(...).unwrap_or(Ordering::Equal)` treats the NaN distance
    /// as equal-to-everything and `min_by` returns the NaN node (index 0)
    /// instead — this assertion is RED until step-2 lands. Also asserts
    /// repeated calls are deterministic (not a silently-arbitrary pick).
    #[test]
    fn nearest_node_picks_true_finite_nearest_over_nan_deterministically() {
        let nodes = [[f64::NAN, 0.0, 0.0], [5.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let target = [1.0, 0.0, 0.0];

        assert_eq!(
            nearest_node(&nodes, target),
            2,
            "true nearest node (dist² = 0.0) must win over the NaN-poisoned \
             node 0, not be silently treated as equal-to-everything"
        );

        for _ in 0..3 {
            assert_eq!(
                nearest_node(&nodes, target),
                2,
                "repeated calls on the same NaN-containing input must yield \
                 the identical index (deterministic, not arbitrary)"
            );
        }
    }

    /// step-1 (positive characterization): on all-finite node coordinates,
    /// `nearest_node` still picks the true nearest node by Euclidean
    /// distance — dist² = [3.61, 0.81, 0.01], so node 2 wins.
    #[test]
    fn nearest_node_picks_true_nearest_on_finite_nodes() {
        let nodes = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
        let target = [1.9, 0.0, 0.0];

        assert_eq!(nearest_node(&nodes, target), 2);
    }

    /// step-3 (RED → GREEN in step-4): a non-finite node/target coordinate
    /// must emit a WARN (telemetry only — the pick itself is already
    /// deterministic via `total_cmp` after step-2). Clean, all-finite input
    /// must stay quiet (no spurious warn).
    #[test]
    fn nearest_node_warns_once_on_non_finite_and_is_quiet_on_finite() {
        use reify_test_support::warn_capturing_subscriber;

        let (subscriber, capture) = warn_capturing_subscriber();
        tracing::subscriber::with_default(subscriber, || {
            let _ = super::nearest_node(&[[f64::NAN, 0.0, 0.0], [1.0, 0.0, 0.0]], [1.0, 0.0, 0.0]);
        });
        capture.assert_count_and_any_message_contains(1, "non-finite");

        let (subscriber, capture) = warn_capturing_subscriber();
        tracing::subscriber::with_default(subscriber, || {
            let nodes = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
            let _ = super::nearest_node(&nodes, [1.9, 0.0, 0.0]);
        });
        capture.assert_count(0);
    }

    /// Amendment (suggestion 1): a *negatively*-signed NaN node coordinate
    /// (e.g. the x86_64 "real indefinite" QNaN bit pattern
    /// `0xFFF8_0000_0000_0000`) must not win the pick either. `total_cmp`
    /// alone ranks a negative-signed NaN below every finite value (and below
    /// `-infinity`), so without the `key` helper's explicit NaN → `+INFINITY`
    /// normalization, this exact case would select the poisoned node instead
    /// of the true nearest — the fail-open the guard exists to prevent.
    #[test]
    fn nearest_node_picks_true_finite_nearest_over_negative_signed_nan() {
        let neg_nan = f64::from_bits(0xFFF8_0000_0000_0000);
        assert!(neg_nan.is_nan(), "fixture must actually be NaN");
        assert!(
            neg_nan.is_sign_negative(),
            "fixture must be a negative-signed NaN"
        );

        let nodes = [[neg_nan, 0.0, 0.0], [5.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let target = [1.0, 0.0, 0.0];

        assert_eq!(
            nearest_node(&nodes, target),
            2,
            "true nearest node (dist² = 0.0) must win over a negative-signed \
             NaN-poisoned node — total_cmp alone ranks negative NaN below \
             every finite value, so an unguarded comparison would wrongly \
             pick the poisoned node here"
        );
    }

    /// Amendment (suggestion 2): non-finite `+infinity`/`-infinity` node
    /// coordinates must not win the pick either, pinning the "non-finite
    /// never wins" contract for the infinite case alongside the NaN cases
    /// above.
    #[test]
    fn nearest_node_picks_true_finite_nearest_over_infinite_coordinates() {
        let nodes = [
            [f64::INFINITY, 0.0, 0.0],
            [f64::NEG_INFINITY, 0.0, 0.0],
            [1.0, 0.0, 0.0],
        ];
        let target = [1.0, 0.0, 0.0];

        assert_eq!(
            nearest_node(&nodes, target),
            2,
            "true finite nearest node must win over both +infinity and \
             -infinity node coordinates"
        );
    }

    /// Task #6878 (PRD leaf β) step-11: close the INV-SF-3 hole the recursive
    /// `extra` slot opens.
    ///
    /// `param extra : DampingDescriptor` is TRAIT-typed, so it accepts any
    /// refinement — including one the trampoline does not implement, and
    /// including a nested `MaterialDamping`. `plan_modal_damping` maps both to
    /// `(alpha, beta) = (0, 0)`, which without a diagnostic would silently drop a
    /// DECLARED additive intent: exactly the shape #6875 was filed to eliminate
    /// one level up, reintroduced one level down.
    ///
    /// A WARNING and not an Error, deliberately. The MSE half IS honoured
    /// (ζ = η/2 is applied and the solve completes), so this is a PARTIAL
    /// degrade, not a failure — the same family as
    /// `W_MechanismModalUnsupportedDamping`, which also reports "your declared
    /// intent is not applied" over a solve that otherwise succeeded. Contrast
    /// `E_ModalDampingMaterialNotDamped`, an Error precisely because there the
    /// declared intent cannot be honoured AT ALL.
    ///
    /// The nested-`MaterialDamping` case warns IDENTICALLY rather than recursing
    /// into a second η/2 term: additive composition of a descriptor with itself is
    /// not a defined semantics in PRD §C5, and silently doubling ζ would be a
    /// worse answer than declining with a warning.
    ///
    /// The SILENCE half is what makes the warning a signal rather than noise:
    /// `extra: NoDamping()` (the stdlib default, i.e. what every real
    /// author-surface `MaterialDamping()` carries) and `extra: RayleighDamping`
    /// must be completely silent, and the code must not fire at all for
    /// `NoDamping` / `RayleighDamping` / absent TOP-level descriptors.
    ///
    /// RED before step-12: the code does not exist, and step-8 drops the nested
    /// descriptor silently.
    #[test]
    fn trampoline_warns_when_material_dampings_extra_is_unsupported() {
        const CODE: &str = "W_ModalDampingUnsupportedExtra";

        /// Solve the shared damped fixture under `damping`, returning the modes
        /// and diagnostics.
        fn solve(damping: Option<Value>) -> (Vec<Value>, Vec<Diagnostic>) {
            let mut option_fields = vec![
                ("n_modes".to_string(), Value::Int(3)),
                (
                    "boundary_conditions".to_string(),
                    Value::List(vec![fixed_support("x_min")]),
                ),
                (
                    "reference_direction".to_string(),
                    Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
                ),
            ];
            if let Some(d) = damping {
                option_fields.push(("damping".to_string(), d));
            }
            let value_inputs = vec![
                damped_material(0.0006),
                length_scalar(0.02),
                length_scalar(0.05),
                length_scalar(0.1),
                modal_options(option_fields),
            ];
            let outcome = solve_modal_analysis_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed {
                result,
                diagnostics,
                ..
            } = outcome
            else {
                panic!("expected a Completed outcome");
            };
            let Value::StructureInstance(data) = &result else {
                panic!("expected a ModalResult StructureInstance, got {result:?}")
            };
            let Some(Value::List(modes)) = data.fields.get("modes") else {
                panic!("ModalResult.modes must be a List")
            };
            (modes.clone(), diagnostics)
        }

        /// `MaterialDamping { extra }`.
        fn material_with_extra(extra: Value) -> Value {
            struct_instance("MaterialDamping", vec![("extra".to_string(), extra)])
        }

        // ── THE WARNING. Two nested descriptors that cannot be honoured. ─────
        for (label, extra, expected_name) in [
            (
                "an unimplemented refinement",
                struct_instance("HystereticDamping", vec![]),
                "HystereticDamping",
            ),
            (
                "a nested MaterialDamping",
                struct_instance("MaterialDamping", vec![]),
                "MaterialDamping",
            ),
        ] {
            let (modes, diagnostics) = solve(Some(material_with_extra(extra)));

            // (i) The MSE half IS honoured — a partial degrade, not a failure.
            assert!(
                !diagnostics.iter().any(|d| d.severity == Severity::Error),
                "{label}: an unsupported `extra` must NOT abort the solve — the \
                 MSE half is applied and only the companion is dropped; got \
                 {diagnostics:?}"
            );
            assert!(
                !modes.is_empty(),
                "{label}: must still return a full modes list"
            );
            let expected_zeta = 0.0006 / 2.0;
            for (i, mode) in modes.iter().enumerate() {
                let Value::StructureInstance(m) = mode else {
                    panic!("{label}: mode {i} must be a Mode StructureInstance")
                };
                let Some(Value::Real(zeta)) = m.fields.get("damping_ratio") else {
                    panic!("{label}: mode {i} damping_ratio must be a Real")
                };
                assert!(
                    (zeta - expected_zeta).abs() / expected_zeta < 1e-9,
                    "{label}: mode {i} ζ must be the MSE half alone, η/2 = \
                     {expected_zeta} (the `extra` companion contributes 0); got \
                     {zeta}"
                );
            }

            // (ii) EXACTLY ONE coded Warning, NAMING the nested descriptor.
            let coded: Vec<&Diagnostic> = diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Warning && d.message.contains(CODE))
                .collect();
            assert_eq!(
                coded.len(),
                1,
                "{label}: expected exactly one {CODE} Warning — zero means the \
                 declared additive intent was dropped SILENTLY, which is the \
                 INV-SF-3 shape this task exists to close; got {diagnostics:?}"
            );
            assert!(
                coded[0].message.contains(expected_name),
                "{label}: the warning must NAME the nested descriptor's runtime \
                 type so the author can locate the dropped companion; got: {}",
                coded[0].message
            );
        }

        // ── THE SILENCE HALF. ───────────────────────────────────────────────
        for (label, damping) in [
            (
                "extra: NoDamping (the stdlib default)",
                Some(material_with_extra(struct_instance("NoDamping", vec![]))),
            ),
            (
                "extra: RayleighDamping",
                Some(material_with_extra(rayleigh_damping(0.0, 1e-4))),
            ),
            (
                "bare MaterialDamping (no extra field)",
                Some(struct_instance("MaterialDamping", vec![])),
            ),
            (
                "top-level NoDamping",
                Some(struct_instance("NoDamping", vec![])),
            ),
            ("top-level RayleighDamping", Some(rayleigh_damping(0.0, 1e-4))),
            ("absent damping field", None),
        ] {
            let (modes, diagnostics) = solve(damping);
            assert!(
                !diagnostics.iter().any(|d| d.message.contains(CODE)),
                "{label}: must emit NO {CODE} diagnostic — the warning is a \
                 signal only if the honourable cases are silent; got \
                 {diagnostics:?}"
            );
            assert!(
                !modes.is_empty(),
                "{label}: must still return a full modes list"
            );
        }
    }

    /// Amendment (reviewer suggestion 3): the FEA path must degrade LOUDLY for a
    /// TOP-LEVEL descriptor it does not implement, not only for a nested one.
    ///
    /// `run_mechanism_modal` has warned here since #6875
    /// (`W_MechanismModalUnsupportedDamping`), and step-12 above made the FEA
    /// path warn for an unhonourable `MaterialDamping.extra`. That left the FEA
    /// path mute for the TOP-level case alone — warning one level down while
    /// staying silent one level up, which is both the INV-SF-3 shape and an
    /// inconsistency with its own sibling producer. The numbers are unchanged
    /// (ζ = 0, full modes list, no Error); only the silence is.
    ///
    /// A WARNING, not an Error, because the solve genuinely succeeds — the
    /// frequencies are correct and only the damping intent is dropped. Same
    /// family as `W_ModalDampingUnsupportedExtra` and
    /// `W_MechanismModalUnsupportedDamping`; contrast
    /// `E_ModalDampingMaterialNotDamped`, an Error because there the declared
    /// intent cannot be honoured at all.
    ///
    /// The code is deliberately NOT a prefix of `W_ModalDampingUnsupportedExtra`
    /// (and vice versa), so the `contains`-based assertions this file uses cannot
    /// conflate the two altitudes; the silence half below asserts exactly that
    /// separation in both directions.
    #[test]
    fn trampoline_warns_when_the_top_level_damping_descriptor_is_unsupported() {
        const CODE: &str = "W_ModalDampingUnsupportedDescriptor";
        const EXTRA_CODE: &str = "W_ModalDampingUnsupportedExtra";

        /// Solve the shared damped fixture under `damping`, returning the modes
        /// and diagnostics. `None` omits the field entirely (the `Absent` case).
        fn solve(damping: Option<Value>) -> (Vec<Value>, Vec<Diagnostic>) {
            let mut option_fields = vec![
                ("n_modes".to_string(), Value::Int(3)),
                (
                    "boundary_conditions".to_string(),
                    Value::List(vec![fixed_support("x_min")]),
                ),
                (
                    "reference_direction".to_string(),
                    Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
                ),
            ];
            if let Some(d) = damping {
                option_fields.push(("damping".to_string(), d));
            }
            let value_inputs = vec![
                damped_material(0.0006),
                length_scalar(0.02),
                length_scalar(0.05),
                length_scalar(0.1),
                modal_options(option_fields),
            ];
            let outcome = solve_modal_analysis_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed {
                result,
                diagnostics,
                ..
            } = outcome
            else {
                panic!("expected a Completed outcome");
            };
            let Value::StructureInstance(data) = &result else {
                panic!("expected a ModalResult StructureInstance, got {result:?}")
            };
            let Some(Value::List(modes)) = data.fields.get("modes") else {
                panic!("ModalResult.modes must be a List")
            };
            (modes.clone(), diagnostics)
        }

        // ── THE WARNING. ────────────────────────────────────────────────────
        let unsupported = struct_instance(
            "HystereticDamping",
            vec![("loss_factor".to_string(), Value::Real(0.02))],
        );
        let (modes, diagnostics) = solve(Some(unsupported));

        // (i) The solve still SUCCEEDS — this is a degrade, not a failure.
        assert!(
            !diagnostics.iter().any(|d| d.severity == Severity::Error),
            "an unimplemented top-level descriptor must NOT abort the solve — \
             the frequencies are correct and only the damping is dropped; got \
             {diagnostics:?}"
        );
        assert!(!modes.is_empty(), "must still return a full modes list");

        // (ii) EXACTLY ONE coded Warning, NAMING the offending descriptor.
        let coded: Vec<&Diagnostic> = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning && d.message.contains(CODE))
            .collect();
        assert_eq!(
            coded.len(),
            1,
            "expected exactly one {CODE} Warning — zero means the FEA path \
             dropped a declared damping descriptor SILENTLY (INV-SF-3), which \
             is what its mechanism sibling has reported since #6875; got \
             {diagnostics:?}"
        );
        assert!(
            coded[0].message.contains("HystereticDamping"),
            "the warning must NAME the offending descriptor's runtime type so \
             the author can locate the dropped intent; got: {}",
            coded[0].message
        );

        // (iii) The degrade is HONEST downstream: ζ really is 0 for every mode.
        // Without this the warning could coexist with a partially-applied
        // descriptor, which is a worse shape than either alone.
        for (i, mode) in modes.iter().enumerate() {
            let Value::StructureInstance(m) = mode else {
                panic!("mode {i} must be a Mode StructureInstance")
            };
            assert_eq!(
                m.fields.get("damping_ratio"),
                Some(&Value::Real(0.0)),
                "mode {i}: an unimplemented descriptor must report ζ = 0 \
                 exactly — the warning is what makes that honest"
            );
        }

        // (iv) The two altitudes must not be conflated: a TOP-level unsupported
        // descriptor is not an `extra` one.
        assert!(
            !diagnostics.iter().any(|d| d.message.contains(EXTRA_CODE)),
            "a top-level unsupported descriptor must NOT also emit \
             {EXTRA_CODE}; got {diagnostics:?}"
        );

        // ── THE SILENCE HALF. ───────────────────────────────────────────────
        // Without it the warning is noise. Note the `MaterialDamping { extra }`
        // arm: it emits the EXTRA code and must not additionally emit this one,
        // which is the other direction of the (iv) separation above.
        for (label, damping) in [
            (
                "top-level NoDamping",
                Some(struct_instance("NoDamping", vec![])),
            ),
            (
                "top-level RayleighDamping",
                Some(rayleigh_damping(0.0, 1e-4)),
            ),
            (
                "top-level MaterialDamping",
                Some(struct_instance("MaterialDamping", vec![])),
            ),
            (
                "MaterialDamping with an unsupported extra",
                Some(struct_instance(
                    "MaterialDamping",
                    vec![(
                        "extra".to_string(),
                        struct_instance("HystereticDamping", vec![]),
                    )],
                )),
            ),
            ("absent damping field", None),
        ] {
            let (modes, diagnostics) = solve(damping);
            assert!(
                !diagnostics.iter().any(|d| d.message.contains(CODE)),
                "{label}: must emit NO {CODE} diagnostic — the warning is a \
                 signal only if the honourable and the one-level-down cases are \
                 silent; got {diagnostics:?}"
            );
            assert!(
                !modes.is_empty(),
                "{label}: must still return a full modes list"
            );
        }
    }

    /// Task #6878 (PRD leaf β) step-9(c): the in-crate twin of B8's loud coded
    /// rejection, plus the boundary the author-surface e2e cannot reach.
    ///
    /// A `MaterialDamping` solve over a material that does not conform to
    /// `trait Damped` must be a LOUD eval-time Error naming the material and the
    /// fix — never modes carrying a silent `damping_ratio = 0` (PRD §C6,
    /// INV-SF-2/SF-6).
    ///
    /// ## The boundary only this altitude can pin
    ///
    /// A material carrying `loss_factor = 0.0` is a CONFORMING, explicitly
    /// UNDAMPED material and must be ACCEPTED (ζ = 0 + ζ_extra, no Error). That
    /// is the case most likely to be wrongly folded into the rejection, since it
    /// produces the same ζ as the rejected case; only [`extract_loss_factor`]'s
    /// `Option` keeps them apart. The author-surface e2e cannot reach it without
    /// a second `structure def`, so it is pinned here where the material value is
    /// built by hand.
    ///
    /// ## INV-SF-2
    ///
    /// The clause asserting `Severity::Error` IS the nonzero-exit assertion:
    /// `cmd_eval`'s severity gate turns any Error-severity diagnostic into a
    /// process exit code of 1 — verified independently on this branch by
    /// observing `reify eval` return 1 on an `E_ModalNoModesComputed` Error.
    ///
    /// RED before step-10: measured on this branch, this exact shape yields a
    /// full modes list with ζ = 0 and zero diagnostics.
    #[test]
    fn trampoline_rejects_material_damping_over_a_non_damped_material() {
        const CODE: &str = "E_ModalDampingMaterialNotDamped";

        /// Solve with an arbitrary material value and damping descriptor.
        /// `damping: None` omits the field entirely — the `Absent` case, which
        /// is a distinct classification from an explicit `NoDamping()`.
        fn solve(material: Value, damping: Option<Value>) -> (Vec<Value>, Vec<Diagnostic>) {
            let mut option_fields = vec![
                ("n_modes".to_string(), Value::Int(3)),
                (
                    "boundary_conditions".to_string(),
                    Value::List(vec![fixed_support("x_min")]),
                ),
                (
                    "reference_direction".to_string(),
                    Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
                ),
            ];
            if let Some(d) = damping {
                option_fields.push(("damping".to_string(), d));
            }
            let value_inputs = vec![
                material,
                length_scalar(0.02),
                length_scalar(0.05),
                length_scalar(0.1),
                modal_options(option_fields),
            ];
            let outcome = solve_modal_analysis_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed {
                result,
                diagnostics,
                ..
            } = outcome
            else {
                panic!("expected a Completed outcome");
            };
            let Value::StructureInstance(data) = &result else {
                panic!("expected a ModalResult StructureInstance, got {result:?}")
            };
            let Some(Value::List(modes)) = data.fields.get("modes") else {
                panic!("ModalResult.modes must be a List")
            };
            (modes.clone(), diagnostics)
        }

        // ── THE REJECTION. A material with a density (so the more fundamental
        // E_ModalNoMassMatrix guard passes) but NO loss_factor. ──────────────
        {
            let (modes, diagnostics) = solve(
                material_with_density(Some(STEEL_DENSITY)),
                Some(struct_instance("MaterialDamping", vec![])),
            );

            let errors: Vec<&Diagnostic> = diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Error)
                .collect();
            assert_eq!(
                errors.len(),
                1,
                "expected EXACTLY ONE Error-severity diagnostic — zero means the \
                 silent ζ = 0 defect is live, more than one means the guard did \
                 not short-circuit; got {diagnostics:?}"
            );
            let message = &errors[0].message;
            assert!(
                message.starts_with(CODE),
                "the diagnostic must start with the message-prefix code `{CODE}`; \
                 got: {message}"
            );
            // NAMES THE MATERIAL. `material_with_density`'s type_name is
            // `ElasticMaterial`, which is what an author would see.
            assert!(
                message.contains("ElasticMaterial"),
                "the diagnostic must name the offending material's runtime type \
                 so the author can locate it; got: {message}"
            );
            // NAMES THE FIX.
            for needle in ["DampedMaterial", "loss_factor"] {
                assert!(
                    message.contains(needle),
                    "the diagnostic must name the fix — it must mention \
                     `{needle}`; got: {message}"
                );
            }
            // DEGENERATE RESULT, not modes carrying ζ = 0. B8's normative
            // wording is "eval error naming the material; NOT damping_ratio = 0".
            assert!(
                modes.is_empty(),
                "the rejection must return the DEGENERATE empty-modes result — a \
                 consumer reading ModalResult without inspecting diagnostics \
                 would otherwise be back in the silent-zero shape (PRD §C6); got \
                 {} modes",
                modes.len()
            );
        }

        // ── THE BOUNDARY: η = 0.0 is a CONFORMER and must be ACCEPTED. ───────
        {
            let (modes, diagnostics) = solve(
                damped_material(0.0),
                Some(struct_instance(
                    "MaterialDamping",
                    vec![("extra".to_string(), rayleigh_damping(0.0, 1e-4))],
                )),
            );
            assert!(
                !diagnostics.iter().any(|d| d.message.contains(CODE)),
                "a material declaring `loss_factor = 0.0` CONFORMS to `Damped` — \
                 it is explicitly undamped, not non-conforming — and must NOT be \
                 rejected; got {diagnostics:?}"
            );
            assert!(
                !diagnostics.iter().any(|d| d.severity == Severity::Error),
                "an explicitly-undamped conforming material is a VALID solve and \
                 must produce no Error at all; got {diagnostics:?}"
            );
            assert!(
                !modes.is_empty(),
                "an explicitly-undamped conforming material must still return a \
                 full modes list — a guard that degenerates a valid solve is \
                 worse than no guard"
            );
            // ζ = η/2 + ζ_extra = 0 + β·ω/2, i.e. the extra companion alone.
            let Value::StructureInstance(m) = &modes[0] else {
                panic!("mode 0 must be a Mode StructureInstance")
            };
            let Some(Value::Scalar { si_value: f, .. }) = m.fields.get("frequency") else {
                panic!("mode 0 frequency must be a Scalar")
            };
            let expected = rayleigh_damping_ratio(0.0, 1e-4, 2.0 * std::f64::consts::PI * f);
            assert!(expected > 0.0, "the fixture β must give a nonzero ζ_extra");
            let Some(Value::Real(zeta)) = m.fields.get("damping_ratio") else {
                panic!("mode 0 damping_ratio must be a Real")
            };
            assert!(
                (zeta - expected).abs() / expected < 1e-9,
                "with η = 0 the MSE half contributes exactly 0, so ζ must be the \
                 `extra` companion alone: expected {expected}, got {zeta}"
            );
        }

        // ── THE SILENCE HALF: the same non-conforming material is perfectly
        // usable under every descriptor that does not need a loss factor. ────
        for (label, damping) in [
            ("NoDamping", Some(struct_instance("NoDamping", vec![]))),
            ("RayleighDamping", Some(rayleigh_damping(0.0, 1e-4))),
            ("absent", None),
        ] {
            let (modes, diagnostics) = solve(material_with_density(Some(STEEL_DENSITY)), damping);
            assert!(
                !diagnostics.iter().any(|d| d.message.contains(CODE)),
                "{label}: a material with no loss_factor is perfectly valid under \
                 a descriptor that does not need one — the rejection must key on \
                 the DESCRIPTOR as well as on conformance; got {diagnostics:?}"
            );
            assert!(
                !modes.is_empty(),
                "{label}: must still return a full modes list"
            );
        }
    }

    /// Solve the shared #6878 CANTILEVER fixture (20 x 50 x 100 mm steel beam,
    /// `FixedSupport(target: face(beam, "x_min"))`, `n_modes = 3`) built from a `Damped`
    /// material of loss factor `eta`, under `damping`, returning `(f, ζ)` per mode.
    ///
    /// Shared by the step-7 additive-composition twin and the step-15 near-zero-band
    /// pin's part (d), so the "the floor swallowed no flexible mode" check runs
    /// against literally the same fixture the B5/B7 identities are asserted on
    /// rather than a copy that could drift away from it.
    ///
    /// The `f > 1.0 Hz` physical-band guard is part of the fixture's contract: this
    /// beam is fully constrained at x_min, so a 0 Hz mode here would mean the BCs
    /// silently stopped being realized and would make every ζ identity vacuously
    /// satisfiable at ζ = 0. The near-zero band is covered by the separate
    /// UNCONSTRAINED fixture in
    /// [`trampoline_floors_material_damping_for_rigid_body_modes`], which is a
    /// different model, not a relaxation of this one.
    fn solve_damped_cantilever(eta: f64, damping: Value) -> Vec<(f64, f64)> {
        let value_inputs = vec![
            damped_material(eta),
            length_scalar(0.02),
            length_scalar(0.05),
            length_scalar(0.1),
            modal_options(vec![
                ("n_modes".to_string(), Value::Int(3)),
                (
                    "boundary_conditions".to_string(),
                    Value::List(vec![fixed_support("x_min")]),
                ),
                ("damping".to_string(), damping),
                (
                    "reference_direction".to_string(),
                    Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
                ),
            ]),
        ];
        let outcome = solve_modal_analysis_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let ComputeOutcome::Completed {
            result,
            diagnostics,
            ..
        } = outcome
        else {
            panic!("expected a Completed outcome");
        };
        assert!(
            !diagnostics.iter().any(|d| d.severity == Severity::Error),
            "a well-formed damped solve must produce no Error diagnostics; \
             got {diagnostics:?}",
        );
        let Value::StructureInstance(data) = &result else {
            panic!("expected a ModalResult StructureInstance, got {result:?}")
        };
        let Some(Value::List(modes)) = data.fields.get("modes") else {
            panic!("ModalResult.modes must be a List")
        };
        assert!(!modes.is_empty(), "a happy-path solve must return ≥ 1 mode");
        modes
            .iter()
            .enumerate()
            .map(|(i, mode)| {
                let Value::StructureInstance(m) = mode else {
                    panic!("mode {i} must be a Mode StructureInstance")
                };
                let f = match m.fields.get("frequency") {
                    Some(Value::Scalar {
                        si_value,
                        dimension,
                    }) if *dimension == DimensionVector::FREQUENCY => *si_value,
                    other => {
                        panic!("mode {i} frequency must be Scalar<Frequency>; got {other:?}")
                    }
                };
                let zeta = match m.fields.get("damping_ratio") {
                    Some(Value::Real(z)) => *z,
                    other => panic!("mode {i} damping_ratio must be Real; got {other:?}"),
                };
                // Physical-band guard: a 0 Hz rigid mode would make every ζ
                // identity below vacuously satisfiable at ζ = 0.
                assert!(
                    f.is_finite() && f > 1.0,
                    "mode {i} frequency {f} Hz must be finite and > 1 Hz"
                );
                (f, zeta)
            })
            .collect()
    }

    /// Task #6878 (PRD leaf β) step-7: the in-crate twin of the three author-
    /// surface arms in
    /// `crates/reify-eval/tests/harness_modal/modal_material_damping_e2e.rs`,
    /// driving [`run_modal_analysis`] directly on hand-built `Value` inputs.
    ///
    /// Pinning the seam at BOTH altitudes is what makes a failure localise: if
    /// this passes and the e2e fails, the defect is in the author surface
    /// (stdlib declaration, ctor lowering, cell wiring); if both fail, it is in
    /// the producer. The e2e cannot be replaced by this test — it is the only
    /// thing that proves an author writing `damping: MaterialDamping()` reaches
    /// this code at all — and this test cannot be replaced by the e2e, because
    /// it runs in a fraction of the e2e's wall clock and so is the fast signal.
    ///
    /// The four arms share ONE geometry and ONE material, so the only thing that
    /// varies between them is the descriptor:
    ///   - `NoDamping`       → ζ == 0.0 exactly            (B4 regression)
    ///   - `RayleighDamping` → ζ == β·ω/2                  (B4 regression)
    ///   - `MaterialDamping` → ζ == η/2, mode-independent  (B5, RED before step-8)
    ///   - `MaterialDamping{extra: Rayleigh}`
    ///     → ζ == η/2 + β·ω/2                              (B7, RED before step-8)
    ///
    /// η comes from the fixture constant the material is BUILT from rather than
    /// a transcribed literal, and ω is recomputed from the SAME f64 the producer
    /// wrote into `Mode.frequency`, so 1e-9 relative is an fp-associativity
    /// guard rather than a fitted tolerance — same discipline as the e2e.
    ///
    /// RED before step-8: measured on this branch, both MaterialDamping arms
    /// yield ζ = 0 for every mode with zero diagnostics.
    #[test]
    fn trampoline_composes_material_damping_additively_with_extra() {
        const ETA: f64 = 0.0006;
        const BETA: f64 = 1e-4;

        // The fixture solve is a module-level helper so step-15's part (d)
        // runs against THIS fixture rather than a copy of it.
        let solve = |damping: Value| solve_damped_cantilever(ETA, damping);

        let rayleigh = || rayleigh_damping(0.0, BETA);
        let none = solve(struct_instance("NoDamping", vec![]));
        let rayl = solve(rayleigh());
        let mat = solve(struct_instance("MaterialDamping", vec![]));
        let both = solve(struct_instance(
            "MaterialDamping",
            vec![("extra".to_string(), rayleigh())],
        ));

        assert_eq!(
            none.len(),
            mat.len(),
            "every arm must return the same mode count — they differ only in \
             the damping descriptor, which is applied after the eigensolve"
        );

        let zeta_material = ETA / 2.0;
        for (i, (&(f_none, z_none), &(f_mat, z_mat))) in none.iter().zip(mat.iter()).enumerate() {
            let (f_rayl, z_rayl) = rayl[i];
            let (f_both, z_both) = both[i];

            // ── B4 (regression, green from the start) ───────────────────────
            assert_eq!(
                z_none, 0.0,
                "mode {i}: NoDamping must give ζ exactly 0.0, got {z_none}"
            );
            let omega = 2.0 * std::f64::consts::PI * f_rayl;
            let zeta_extra = rayleigh_damping_ratio(0.0, BETA, omega);
            assert!(
                zeta_extra > 0.0,
                "mode {i}: the fixture β must give a nonzero Rayleigh ζ"
            );
            assert!(
                (z_rayl - zeta_extra).abs() / zeta_extra < 1e-9,
                "mode {i}: RayleighDamping ζ {z_rayl} must equal the closed form \
                 {zeta_extra} — #6878 must not perturb the pre-existing path"
            );
            // Damping is applied after the eigensolve, so it must not move a
            // single frequency bit on ANY arm.
            for (label, f) in [("rayl", f_rayl), ("mat", f_mat), ("both", f_both)] {
                assert_eq!(
                    f, f_none,
                    "mode {i}: the `{label}` arm's frequency must be BIT-FOR-BIT \
                     equal to the undamped one — damping never touches the \
                     eigensolve, and the assembly cache key deliberately \
                     excludes it"
                );
            }

            // ── B5: ζ = η/2 exactly, and mode-INDEPENDENT ───────────────────
            assert!(
                z_mat > 0.0,
                "mode {i}: MaterialDamping must give a POSITIVE ζ (expected \
                 η/2 = {zeta_material}), got {z_mat}. Exactly 0 means the \
                 producer silently dropped the descriptor (INV-SF-3)"
            );
            assert!(
                (z_mat - zeta_material).abs() / zeta_material < 1e-9,
                "mode {i}: MaterialDamping ζ {z_mat} must equal η/2 = \
                 {zeta_material}. With ONE material the modal-strain-energy \
                 ratio is ≡ 1 for any mode shape (PRD §C5), so this is an \
                 algebraic identity, not a converged value"
            );
            assert_eq!(
                z_mat, mat[0].1,
                "mode {i}: ζ_material must be MODE-INDEPENDENT — the degenerate \
                 energy ratio is 1 for every φ, so all modes must agree \
                 bit-for-bit"
            );

            // ── B7: additive composition, two independent statements ────────
            let expected = zeta_material + zeta_extra;
            assert!(
                (z_both - expected).abs() / expected < 1e-9,
                "mode {i}: MaterialDamping(extra: Rayleigh) ζ {z_both} must \
                 equal η/2 + ζ_extra = {zeta_material} + {zeta_extra} = \
                 {expected}"
            );
            let delta = z_both - z_mat;
            assert!(
                (delta - z_rayl).abs() / z_rayl < 1e-9,
                "mode {i}: composition must be ADDITIVE — ζ_both − ζ_mat = \
                 {delta} must equal the standalone ζ_rayl = {z_rayl}. This claim \
                 is independent of either closed form"
            );
        }
    }

    /// Task #6878 (PRD leaf β) step-15: producer-altitude coverage for the
    /// NEAR-ZERO-ω band under `MaterialDamping` — the arm every other fixture in
    /// this suite structurally excludes, because both the in-crate step-7 twin
    /// and its e2e counterpart assert `f > 1.0 Hz` in a physical-band guard.
    ///
    /// MEASURED on this machine (42 modes requested and emitted, bare
    /// `MaterialDamping()` over a `Damped` steel with η = 0.0006 ⇒ η/2 = 3e-4):
    ///
    /// ```text
    ///   modes 0–3   f == 0.0 EXACTLY (the λ ≤ 0 clamp)   → ζ = 0
    ///   mode  4     f = 9.500896147742872e-4 Hz          → ζ = 3e-4
    ///   mode  5     f = 1.4744505133453335e-3 Hz         → ζ = 3e-4
    ///   modes 6–41  f = 1.676e4 … 1.222e5 Hz (flexible)  → ζ = 3e-4
    ///   6 × W_ModalRigidBodyMode (modes 0–5), no Error
    /// ```
    ///
    /// FOUR modes land at exactly `f == 0.0`, so the reviewer's case is pinned
    /// here end-to-end and not only at helper altitude — assertion (c) below
    /// asserts ζ == 0.0 on each of them by index. Their COUNT is deliberately
    /// not asserted: the sign of a rigid-body eigenvalue is numerical noise and
    /// not architecture-stable, so only their EXISTENCE and their ζ are pinned.
    ///
    /// Modes 4 and 5 are the reason the two near-zero thresholds must not be
    /// conflated: `is_rigid_body_mode(ω, 1.0)` flags them (ω ≈ 6e-3 / 9e-3 rad/s,
    /// hence six warnings), but both sit far ABOVE `MIN_OMEGA_FOR_DAMPING = 1e-9`,
    /// so they correctly receive the full η/2. The floor is a singularity guard,
    /// not the rigid-body *diagnostic* tolerance.
    ///
    /// The expectation is written OUT LONGHAND rather than by calling
    /// `total_damping_ratio`: routing the assertion through the same helper the
    /// producer calls would make it a tautology that a producer re-inlining
    /// `zeta_material + rayleigh_damping_ratio(..)` — the step-8 defect — would
    /// still pass.
    ///
    /// Discrimination CHECKED, not assumed: reverting [`run_modal_analysis`]'s
    /// per-mode `total_damping_ratio(..)` call to the step-8
    /// `plan.zeta_material + rayleigh_damping_ratio(..)` form makes this test
    /// RED at mode 0, so it genuinely pins the floor rather than passing on both
    /// sides of the fix. (The revert was local and is not committed.)
    #[test]
    fn trampoline_floors_material_damping_for_rigid_body_modes() {
        const ETA: f64 = 0.0006;

        // UNCONSTRAINED (empty BCs) — a free 3-D body admits six rigid-body
        // modes (ω ≈ 0). Recipe lifted from
        // `solve_modal_core_flags_rigid_body_modes_when_unconstrained`, which
        // measures that it exposes them: n_modes ≥ n_free/2 forces the dense
        // generalized regime, which handles the singular `K_free` without the
        // shift-invert Cholesky panic.
        let (length, width, height) = (0.02_f64, 0.05_f64, 0.1_f64);
        let n_free = 3 * build_beam_mesh(length, width, height).nodes.len();

        let value_inputs = vec![
            damped_material(ETA),
            length_scalar(length),
            length_scalar(width),
            length_scalar(height),
            modal_options(vec![
                ("n_modes".to_string(), Value::Int((n_free / 2) as i64)),
                // Empty — the whole point of the fixture.
                ("boundary_conditions".to_string(), Value::List(vec![])),
                (
                    "damping".to_string(),
                    struct_instance("MaterialDamping", vec![]),
                ),
                (
                    "reference_direction".to_string(),
                    Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
                ),
            ]),
        ];

        let outcome = solve_modal_analysis_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let ComputeOutcome::Completed {
            result,
            diagnostics,
            ..
        } = outcome
        else {
            panic!("expected a Completed outcome");
        };

        // Extend the step-9 silence arm onto this fixture: the material CONFORMS
        // to `Damped` and the `extra` is the `NoDamping()` default, so the new
        // floor path must not smuggle in either coded diagnostic. Only
        // `W_ModalRigidBodyMode` is expected here.
        for code in [
            "E_ModalDampingMaterialNotDamped",
            "W_ModalDampingUnsupportedExtra",
        ] {
            assert!(
                !diagnostics.iter().any(|d| d.message.starts_with(code)),
                "unconstrained MaterialDamping solve over a conforming material \
                 must not emit {code}; got {diagnostics:?}"
            );
        }
        assert!(
            !diagnostics.iter().any(|d| d.severity == Severity::Error),
            "an unconstrained solve is a WARNING condition, not an Error; \
             got {diagnostics:?}"
        );

        let Value::StructureInstance(data) = &result else {
            panic!("expected a ModalResult StructureInstance, got {result:?}")
        };
        let Some(Value::List(modes)) = data.fields.get("modes") else {
            panic!("ModalResult.modes must be a List")
        };
        assert!(!modes.is_empty(), "the solve must return ≥ 1 mode");

        let per_mode: Vec<(f64, f64)> = modes
            .iter()
            .enumerate()
            .map(|(i, mode)| {
                let Value::StructureInstance(m) = mode else {
                    panic!("mode {i} must be a Mode StructureInstance")
                };
                let f = match m.fields.get("frequency") {
                    Some(Value::Scalar {
                        si_value,
                        dimension,
                    }) if *dimension == DimensionVector::FREQUENCY => *si_value,
                    other => panic!("mode {i} frequency must be Scalar<Frequency>; got {other:?}"),
                };
                let zeta = match m.fields.get("damping_ratio") {
                    Some(Value::Real(z)) => *z,
                    other => panic!("mode {i} damping_ratio must be Real; got {other:?}"),
                };
                (f, zeta)
            })
            .collect();

        // (a) THE INVARIANT, over EVERY emitted mode. Longhand on purpose.
        let omega_of = |f: f64| 2.0 * std::f64::consts::PI * f;
        for (i, &(f, zeta)) in per_mode.iter().enumerate() {
            let omega = omega_of(f);
            // Bare `MaterialDamping()` ⇒ (α, β) = (0, 0), so the Rayleigh half is
            // written out with its own zero coefficients rather than dropped —
            // the shape of the composed formula is part of what is being pinned.
            let expected = if omega.abs() <= 1e-9 {
                0.0
            } else {
                ETA / 2.0 + (0.0 + 0.0 * omega * omega) / (2.0 * omega)
            };
            if expected == 0.0 {
                assert_eq!(
                    zeta, 0.0,
                    "mode {i} (f = {f} Hz, ω = {omega}) is under the ω-floor: it \
                     stores no strain energy, so the modal-strain-energy ratio is \
                     0/0 — UNDEFINED, not 1 — and ζ must be exactly 0, not η/2"
                );
            } else {
                assert!(
                    (zeta - expected).abs() / expected < 1e-9,
                    "mode {i} (f = {f} Hz) is above the ω-floor: ζ {zeta} must \
                     equal η/2 = {expected}"
                );
            }
        }

        // (b) NON-VACUITY of the near-zero regime. Without this a future change
        // that quietly stops returning rigid modes would leave (a) silently
        // passing over a purely flexible spectrum. 1.0 rad/s is the sibling
        // test's measured tolerance, sitting in the gap between the rigid modes
        // and the first flexible one.
        let rigid_count = per_mode
            .iter()
            .filter(|&&(f, _)| is_rigid_body_mode(omega_of(f), 1.0))
            .count();
        assert!(
            rigid_count >= 1,
            "fixture must expose ≥1 near-zero mode or (a) is vacuous; got {rigid_count}"
        );
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.starts_with("W_ModalRigidBodyMode")),
            "the fixture must be the under-constrained one it claims to be; \
             got {diagnostics:?}"
        );

        // (c) The reviewer's EXACT case, observed at producer altitude: a mode
        // whose frequency is exactly 0.0 (the `eigenvalue_to_frequency_hz`
        // λ ≤ 0 clamp) reports ζ = 0, not η/2. Measured: four such modes here.
        // Their COUNT is numerical noise (the sign of a rigid-body eigenvalue is
        // not architecture-stable), so only their EXISTENCE and their ζ are
        // asserted — never how many there are.
        let exact_zero: Vec<usize> = per_mode
            .iter()
            .enumerate()
            .filter(|&(_, &(f, _))| f == 0.0)
            .map(|(i, _)| i)
            .collect();
        assert!(
            !exact_zero.is_empty(),
            "expected ≥1 mode at exactly f == 0.0 on this fixture (measured: 4); \
             got {per_mode:?}"
        );
        for &i in &exact_zero {
            assert_eq!(
                per_mode[i].1,
                0.0,
                "mode {i} has f == 0.0 exactly — ζ must be exactly 0.0"
            );
        }

        // (d) The PHYSICAL BAND is UNAFFECTED — the floor swallowed no flexible
        // mode. Same helper, so this runs against literally the step-7 fixture.
        let cantilever = solve_damped_cantilever(ETA, struct_instance("MaterialDamping", vec![]));
        assert!(!cantilever.is_empty(), "the cantilever fixture must return modes");
        for (i, &(f, zeta)) in cantilever.iter().enumerate() {
            assert!(
                (zeta - ETA / 2.0).abs() / (ETA / 2.0) < 1e-9,
                "constrained mode {i} (f = {f} Hz) must still get exactly η/2 = \
                 {}; got {zeta}",
                ETA / 2.0
            );
        }
    }

    /// Amendment (suggestion 2): `solve_modal_analysis_trampoline` happy path — a
    /// clamped steel beam with a `RayleighDamping` option yields a well-shaped
    /// `ModalResult` (non-empty modes, positive matrix norms, ascending finite
    /// frequencies) whose per-mode `damping_ratio` matches the Rayleigh formula
    /// ζ = (α + β·ω²)/(2ω) — exercising the trampoline shaping the e2e tests
    /// (steps 15/17) cover only release-gated and end-to-end.
    #[test]
    fn trampoline_shapes_modal_result_with_rayleigh_damping() {
        let (alpha, beta) = (0.5_f64, 1e-6_f64);
        let value_inputs = vec![
            material_with_density(Some(STEEL_DENSITY)),
            length_scalar(0.02), // length
            length_scalar(0.05), // width
            length_scalar(0.1),  // height
            modal_options(vec![
                ("n_modes".to_string(), Value::Int(3)),
                (
                    "boundary_conditions".to_string(),
                    Value::List(vec![fixed_support("x_min")]),
                ),
                ("damping".to_string(), rayleigh_damping(alpha, beta)),
                (
                    "reference_direction".to_string(),
                    Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
                ),
            ]),
        ];

        let outcome = solve_modal_analysis_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );

        let ComputeOutcome::Completed {
            result,
            diagnostics,
            ..
        } = outcome
        else {
            panic!("expected a Completed outcome");
        };
        // A well-constrained clamped beam produces no Error diagnostics.
        assert!(
            !diagnostics.iter().any(|d| d.severity == Severity::Error),
            "clamped beam must not produce Error diagnostics; got {diagnostics:?}",
        );

        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!("expected a ModalResult StructureInstance, got {other:?}"),
        };
        assert_eq!(data.type_name, "ModalResult");

        // Matrix-norm diagnostics are positive (a real assembly ran).
        for field in ["mass_matrix_norm", "stiffness_matrix_norm"] {
            match data.fields.get(&field.to_string()) {
                Some(Value::Real(v)) => assert!(*v > 0.0, "{field} must be > 0; got {v}"),
                other => panic!("{field} must be a positive Real; got {other:?}"),
            }
        }

        let modes = match data.fields.get("modes") {
            Some(Value::List(m)) => m,
            other => panic!("ModalResult.modes must be a List; got {other:?}"),
        };
        assert!(!modes.is_empty(), "happy-path solve must return ≥ 1 mode");

        // Each mode is well-shaped; frequencies finite/positive/ascending; the
        // damping_ratio matches the Rayleigh formula for that mode's ω.
        let mut prev_f = f64::NEG_INFINITY;
        for (i, mode) in modes.iter().enumerate() {
            let m = match mode {
                Value::StructureInstance(d) => d,
                other => panic!("mode {i} must be a Mode StructureInstance; got {other:?}"),
            };
            assert_eq!(m.type_name, "Mode");

            // `Mode.frequency : Frequency` (modal_analysis.ri, task 4548) — the
            // producer emits a dimensioned `Value::Scalar { FREQUENCY }`, not a
            // bare `Value::Real`. Match the variant explicitly and assert the
            // dimension is FREQUENCY (Hz = s⁻¹) before extracting si_value.
            let f = match m.fields.get("frequency") {
                Some(Value::Scalar {
                    si_value,
                    dimension,
                }) if *dimension == DimensionVector::FREQUENCY => *si_value,
                other => {
                    panic!("mode {i} frequency must be Scalar<Frequency>; got {other:?}")
                }
            };
            assert!(
                f.is_finite() && f > 0.0,
                "mode {i} frequency {f} must be finite > 0"
            );
            assert!(
                f >= prev_f,
                "modes must be ascending by frequency: {f} < {prev_f}"
            );
            prev_f = f;

            let omega = 2.0 * std::f64::consts::PI * f;
            let expected = rayleigh_damping_ratio(alpha, beta, omega);
            assert!(
                expected > 0.0,
                "fixture (α, β) must give nonzero ζ (≠ NoDamping)"
            );
            match m.fields.get("damping_ratio") {
                Some(Value::Real(zeta)) => assert!(
                    (zeta - expected).abs() < 1e-12,
                    "mode {i} damping_ratio {zeta} != Rayleigh {expected}",
                ),
                other => panic!("mode {i} damping_ratio must be Real; got {other:?}"),
            }
            assert!(
                matches!(m.fields.get("participation_mass"), Some(Value::Real(_))),
                "mode {i} participation_mass must be Real",
            );
        }
    }

    /// step-1 (RED → GREEN in step-2): trampoline serializes Mode.shape as a
    /// per-node `Value::List<Vector3<Dimensionless>>`.
    ///
    /// Structural checks: shape is `Value::List` of length `n_nodes`; each
    /// element is `Value::Vector([Real, Real, Real])`; clamped-face nodes have
    /// exactly (0.0, 0.0, 0.0); at least one component is nonzero (mode
    /// carries real data, not the Undef placeholder).
    #[test]
    fn trampoline_serializes_mode_shape_as_per_node_vectors() {
        let value_inputs = vec![
            material_with_density(Some(STEEL_DENSITY)),
            length_scalar(0.02),
            length_scalar(0.05),
            length_scalar(0.1),
            modal_options(vec![
                ("n_modes".to_string(), Value::Int(3)),
                (
                    "boundary_conditions".to_string(),
                    Value::List(vec![fixed_support("x_min")]),
                ),
                (
                    "reference_direction".to_string(),
                    Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
                ),
            ]),
        ];
        let outcome = solve_modal_analysis_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let ComputeOutcome::Completed { result, .. } = outcome else {
            panic!("expected a Completed outcome");
        };
        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!("expected a ModalResult StructureInstance; got {other:?}"),
        };
        let modes = match data.fields.get("modes") {
            Some(Value::List(m)) => m,
            other => panic!("ModalResult.modes must be a List; got {other:?}"),
        };
        assert!(!modes.is_empty(), "happy-path solve must return ≥ 1 mode");

        let mesh = build_beam_mesh(0.02, 0.05, 0.1);
        let n_nodes = mesh.nodes.len();

        for (i, mode) in modes.iter().enumerate() {
            let m = match mode {
                Value::StructureInstance(d) => d,
                other => panic!("mode {i} must be a Mode StructureInstance; got {other:?}"),
            };
            let shape = match m.fields.get("shape") {
                Some(v) => v,
                None => panic!("mode {i} missing 'shape' field"),
            };
            let nodes = match shape {
                Value::List(ns) => ns,
                other => panic!("mode {i} shape must be Value::List; got {other:?}"),
            };
            assert_eq!(
                nodes.len(),
                n_nodes,
                "mode {i} shape must have {n_nodes} per-node vectors; got {}",
                nodes.len(),
            );
            let mut any_nonzero = false;
            for (j, node_val) in nodes.iter().enumerate() {
                let comps = match node_val {
                    Value::Vector(c) => c,
                    other => {
                        panic!("mode {i} shape[{j}] must be Value::Vector; got {other:?}")
                    }
                };
                assert_eq!(
                    comps.len(),
                    3,
                    "mode {i} shape[{j}] Vector must have 3 components; got {}",
                    comps.len(),
                );
                for (k, comp) in comps.iter().enumerate() {
                    assert!(
                        matches!(comp, Value::Real(_)),
                        "mode {i} shape[{j}][{k}] must be Value::Real; got {comp:?}",
                    );
                }
                // Clamped x_min face nodes must be exactly (0.0, 0.0, 0.0).
                if mesh.nodes[j][0] <= 1e-9 {
                    for (k, comp) in comps.iter().enumerate() {
                        let Value::Real(v) = comp else { unreachable!() };
                        assert_eq!(
                            *v, 0.0,
                            "mode {i} shape[{j}][{k}] on clamped face must be exactly 0.0; got {v}",
                        );
                    }
                }
                for comp in comps.iter() {
                    if let Value::Real(v) = comp
                        && *v != 0.0
                    {
                        any_nonzero = true;
                    }
                }
            }
            assert!(
                any_nonzero,
                "mode {i} shape must have ≥ 1 nonzero component (not Undef / all-zero)",
            );
        }
    }

    /// step-1 (RED → GREEN in step-2): trampoline's serialized `modes[0].shape`
    /// equals `solve_modal_core` phi_full[0] reshaped to `List<Vector3>`.
    ///
    /// Both paths use the same deterministic dense eigensolver with identical
    /// mesh/BCs/opts/material — exact `Value` equality holds (no tolerance).
    #[test]
    fn trampoline_mode_shape_matches_core_phi_full() {
        let length = 0.02_f64;
        let width = 0.05_f64;
        let height = 0.1_f64;

        // Oracle: direct solve_modal_core call with the same inputs the trampoline uses.
        let mesh = build_beam_mesh(length, width, height);
        let (bcs, _) = clamp_x_min_face(&mesh.nodes);
        let eigen_opts = EigenSolverOptions {
            n_modes: 3,
            tol: 1e-9,
            max_iters: 200,
            sigma: 0.0,
        };
        let core = solve_modal_core(
            ModalMesh::P1(&mesh),
            STEEL_DENSITY,
            &steel(),
            [0.0, 0.0, 1.0],
            &bcs,
            &eigen_opts,
        );
        assert!(
            !core.phi_full.is_empty(),
            "oracle must return ≥ 1 phi_full vector"
        );

        // Reshape phi_full[0] into the expected List<Vector3<Dimensionless>>.
        let expected = Value::List(
            core.phi_full[0]
                .chunks_exact(3)
                .map(|c| {
                    Value::Vector(vec![
                        Value::Real(c[0]),
                        Value::Real(c[1]),
                        Value::Real(c[2]),
                    ])
                })
                .collect(),
        );

        // Trampoline call with equivalent value_inputs.
        let value_inputs = vec![
            material_with_density(Some(STEEL_DENSITY)),
            length_scalar(length),
            length_scalar(width),
            length_scalar(height),
            modal_options(vec![
                ("n_modes".to_string(), Value::Int(3)),
                (
                    "boundary_conditions".to_string(),
                    Value::List(vec![fixed_support("x_min")]),
                ),
                (
                    "reference_direction".to_string(),
                    Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
                ),
            ]),
        ];
        let outcome = solve_modal_analysis_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let ComputeOutcome::Completed { result, .. } = outcome else {
            panic!("expected a Completed outcome");
        };
        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!("expected ModalResult StructureInstance; got {other:?}"),
        };
        let modes = match data.fields.get("modes") {
            Some(Value::List(m)) => m,
            other => panic!("ModalResult.modes must be a List; got {other:?}"),
        };
        assert!(!modes.is_empty(), "trampoline must return ≥ 1 mode");
        let mode0 = match &modes[0] {
            Value::StructureInstance(d) => d,
            other => panic!("modes[0] must be a Mode StructureInstance; got {other:?}"),
        };
        let got_shape = match mode0.fields.get("shape") {
            Some(v) => v.clone(),
            None => panic!("modes[0] missing 'shape' field"),
        };
        assert_eq!(
            got_shape, expected,
            "modes[0].shape must equal solve_modal_core phi_full[0] reshaped to List<Vector3>",
        );
    }

    /// step-9 (RED → GREEN in step-10): the trampoline honors
    /// `ModalOptions.element_order` end-to-end.
    ///
    /// `solve_modal_analysis_trampoline` must read the `element_order` enum field
    /// and dispatch `solve_modal_core` at that order. An `ElementOrder.P2` option
    /// promotes the beam mesh (inserting edge-midpoint nodes) BEFORE assembling
    /// K/M, so the serialized `Mode.shape` carries one per-node `Vector3` for every
    /// PROMOTED node — strictly more than the P1 node count. A missing
    /// `element_order` field must keep the P1 path (back-compat), so its shape
    /// length equals the P1 mesh node count.
    ///
    /// The two orders are distinguished by the serialized mode-shape length
    /// (= node count): P2 > P1. Both must Complete with a non-empty modes list and
    /// no Error diagnostics (the exact P2 mass is PD, so the eigensolve runs clean)
    /// — i.e. the P2 path genuinely ran rather than silently falling back to P1.
    ///
    /// RED: the trampoline hard-codes `ElementOrder::P1` and ignores the field, so
    /// the `element_order = P2` run produces the SAME (P1) node count as the
    /// default run — the `p2 == promoted` / `p2 > p1` assertions fail until step 10
    /// wires `extract_element_order` (and the promoted-node-set BC realization)
    /// through.
    #[test]
    fn trampoline_honors_element_order_p2() {
        let length = 0.02_f64; // X — beam axis (short → coarse promoted mesh)
        let width = 0.05_f64; // Y — width
        let height = 0.1_f64; // Z — bending axis

        // Expected node counts, via the SAME shared helpers the trampoline /
        // solve_modal_core use, so they track any mesh change: P1 = the beam-mesh
        // node count; P2 = the promoted (edge-midpoint-inserted) node count.
        let mesh = build_beam_mesh(length, width, height);
        let n_nodes_p1 = mesh.nodes.len();
        let (nodes_p2, _tets_p2) = promote_tets_to_p2(&mesh.nodes, &mesh.tets);
        let n_nodes_p2 = nodes_p2.len();
        assert!(
            n_nodes_p2 > n_nodes_p1,
            "P2 promotion must add nodes for the fixture to discriminate the order: \
             {n_nodes_p2} !> {n_nodes_p1}",
        );

        // Shared cantilever fixture inputs; only the `element_order` field differs.
        let make_inputs = |order_field: Option<Value>| {
            let mut opt_fields = vec![
                ("n_modes".to_string(), Value::Int(3)),
                (
                    "boundary_conditions".to_string(),
                    Value::List(vec![fixed_support("x_min")]),
                ),
                (
                    "reference_direction".to_string(),
                    Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]),
                ),
            ];
            if let Some(order) = order_field {
                opt_fields.push(("element_order".to_string(), order));
            }
            vec![
                material_with_density(Some(STEEL_DENSITY)),
                length_scalar(length),
                length_scalar(width),
                length_scalar(height),
                modal_options(opt_fields),
            ]
        };

        // Run the trampoline and return the serialized `modes[0].shape` length
        // (= the solve's node count for that order), asserting along the way that
        // the outcome Completed cleanly with a non-empty modes list and no Error
        // diagnostics (the P2 path actually ran, not a degenerate short-circuit).
        let run = |inputs: Vec<Value>| -> usize {
            let outcome = solve_modal_analysis_trampoline(
                &inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed {
                result,
                diagnostics,
                ..
            } = outcome
            else {
                panic!("expected a Completed outcome");
            };
            assert!(
                !diagnostics.iter().any(|d| d.severity == Severity::Error),
                "clamped beam must not produce Error diagnostics; got {diagnostics:?}",
            );
            let data = match &result {
                Value::StructureInstance(d) => d,
                other => panic!("expected a ModalResult StructureInstance; got {other:?}"),
            };
            let modes = match data.fields.get("modes") {
                Some(Value::List(m)) => m,
                other => panic!("ModalResult.modes must be a List; got {other:?}"),
            };
            assert!(!modes.is_empty(), "solve must return ≥ 1 mode");
            let mode0 = match &modes[0] {
                Value::StructureInstance(d) => d,
                other => panic!("modes[0] must be a Mode StructureInstance; got {other:?}"),
            };
            match mode0.fields.get("shape") {
                Some(Value::List(nodes)) => nodes.len(),
                other => panic!("modes[0].shape must be a List; got {other:?}"),
            }
        };

        // (a) `element_order = ElementOrder.P2` → the P2 path → promoted node count.
        let p2_order = Value::Enum {
            type_name: "ElementOrder".to_string(),
            variant: "P2".to_string(),
            payload: vec![],
        };
        let p2_shape_len = run(make_inputs(Some(p2_order)));

        // (b) absent `element_order` → the P1 path (back-compat) → P1 node count.
        let p1_shape_len = run(make_inputs(None));

        assert_eq!(
            p2_shape_len, n_nodes_p2,
            "element_order=P2 must run the P2 path (promoted node count {n_nodes_p2}); \
             got a {p2_shape_len}-node mode shape",
        );
        assert_eq!(
            p1_shape_len, n_nodes_p1,
            "absent element_order must keep the P1 path (node count {n_nodes_p1}); \
             got a {p1_shape_len}-node mode shape",
        );

        // (c) the two paths are observably distinct — proving the field switched the
        //     element order rather than both falling through to a single default.
        assert!(
            p2_shape_len > p1_shape_len,
            "P2 mode shape ({p2_shape_len} nodes) must exceed P1 ({p1_shape_len}); \
             the trampoline must honor ModalOptions.element_order",
        );
    }

    // -- task ι: transient_response / displacement_at trampoline fixtures ------

    /// A `Vector3<Dimensionless>` runtime value — the per-node `Value::Vector(
    /// [Real;3])` encoding `mode_shape_value` and `read_vec3` traffic in.
    fn vec3_value(v: [f64; 3]) -> Value {
        Value::Vector(vec![
            Value::Real(v[0]),
            Value::Real(v[1]),
            Value::Real(v[2]),
        ])
    }

    /// The SI magnitude of a numeric result value, read test-locally so the
    /// assertions do not lean on a production reader.
    fn si_of(value: &Value) -> f64 {
        match value {
            Value::Scalar { si_value, .. } => *si_value,
            Value::Real(r) => *r,
            Value::Int(n) => *n as f64,
            other => panic!("expected a number, got {other:?}"),
        }
    }

    /// [`si_of`] over every entry of a `Value::List`.
    fn si_list(value: &Value) -> Vec<f64> {
        match value {
            Value::List(items) => items.iter().map(si_of).collect(),
            other => panic!("expected a list, got {other:?}"),
        }
    }

    /// A `Time` scalar (SI seconds), as the trampoline reads `t_start/t_end/dt`.
    fn time_scalar(s: f64) -> Value {
        Value::Scalar {
            si_value: s,
            dimension: DimensionVector::TIME,
        }
    }

    /// Build a synthetic `Mode` StructureInstance with a known frequency (Hz),
    /// damping ratio, and full-DOF mode shape `phi_full` (length 3·n_nodes,
    /// serialized via the production `mode_shape_value`). `participation_mass` is
    /// a placeholder — the transient trampolines never read it.
    fn mode_struct(frequency_hz: f64, damping_ratio: f64, phi_full: &[f64]) -> Value {
        struct_instance(
            "Mode",
            vec![
                // Faithful to the producer: `Mode.frequency : Frequency`
                // emits a dimensioned Scalar (task 4548), not a bare Real.
                (
                    "frequency".to_string(),
                    Value::Scalar {
                        si_value: frequency_hz,
                        dimension: DimensionVector::FREQUENCY,
                    },
                ),
                ("shape".to_string(), mode_shape_value(phi_full)),
                ("participation_mass".to_string(), Value::Real(0.0)),
                ("damping_ratio".to_string(), Value::Real(damping_ratio)),
            ],
        )
    }

    /// Build a synthetic `ModalResult` carrying the given `modes` — the only field
    /// the transient trampolines read; the rest mirror the degenerate shape.
    fn modal_result_with_modes(modes: Vec<Value>) -> Value {
        struct_instance(
            "ModalResult",
            vec![
                ("part".to_string(), Value::String(String::new())),
                ("modes".to_string(), Value::List(modes)),
                ("boundary_conditions".to_string(), Value::List(Vec::new())),
                ("damping".to_string(), Value::Undef),
                ("mass_matrix_norm".to_string(), Value::Real(0.0)),
                ("stiffness_matrix_norm".to_string(), Value::Real(0.0)),
            ],
        )
    }

    /// A `StepForce { at, direction, magnitude, start_time }` instance.
    fn step_force(at: &str, dir: [f64; 3], magnitude_n: f64, start_time_s: f64) -> Value {
        struct_instance(
            "StepForce",
            vec![
                ("at".to_string(), Value::String(at.to_string())),
                ("direction".to_string(), vec3_value(dir)),
                (
                    "magnitude".to_string(),
                    Value::Scalar {
                        si_value: magnitude_n,
                        dimension: DimensionVector::FORCE,
                    },
                ),
                ("start_time".to_string(), time_scalar(start_time_s)),
            ],
        )
    }

    /// A `ForcingTimeHistory { part, sources }` instance.
    fn forcing_history(sources: Vec<Value>) -> Value {
        struct_instance(
            "ForcingTimeHistory",
            vec![
                ("part".to_string(), Value::String(String::new())),
                ("sources".to_string(), Value::List(sources)),
            ],
        )
    }

    /// A synthetic `DisplacementTimeHistory { part, modal_result, t_samples,
    /// mode_coords }` instance — the fields `displacement_at` reads. `t_samples_s`
    /// is a List<Time> (SI seconds); `mode_coords` is the n_modes × n_times modal
    /// coordinate matrix, shaped as a List<List<Real>>.
    fn displacement_history(
        modal_result: Value,
        t_samples_s: &[f64],
        mode_coords: &[Vec<f64>],
    ) -> Value {
        let t_samples = Value::List(t_samples_s.iter().map(|&s| time_scalar(s)).collect());
        let coords = Value::List(
            mode_coords
                .iter()
                .map(|series| Value::List(series.iter().map(|&c| Value::Real(c)).collect()))
                .collect(),
        );
        struct_instance(
            "DisplacementTimeHistory",
            vec![
                ("part".to_string(), Value::String(String::new())),
                ("modal_result".to_string(), modal_result),
                ("t_samples".to_string(), t_samples),
                ("mode_coords".to_string(), coords),
            ],
        )
    }

    /// step-11 (RED → GREEN in step-12): the `transient_response` trampoline
    /// happy path produces a well-shaped `DisplacementTimeHistory`.
    ///
    /// Build a synthetic 2-mode ModalResult (known frequency / damping_ratio /
    /// per-node Φ shape) and a ForcingTimeHistory carrying one StepForce at the
    /// fundamental antinode ("tip"), then call the trampoline over a uniform grid.
    /// Assert the returned DisplacementTimeHistory:
    ///   - `t_samples` length == the `uniform_time_grid` count,
    ///   - `mode_coords` outer length == n_modes (2),
    ///   - each `mode_coords` inner length == n_times,
    ///   - `modal_result` is echoed (a 2-mode ModalResult),
    ///   - every modal coordinate (and time sample) is finite.
    ///
    /// RED: the step-10 stub returns a degenerate empty history (0 samples / 0
    /// modes), so the length assertions fail.
    #[test]
    fn transient_response_happy_path_shapes_displacement_history() {
        // Two modes, each a 3-node shape; node 2 is the fundamental antinode
        // (max ‖Φ₀‖), so a "tip" StepForce projects onto it with a nonzero coeff.
        let mode0 = mode_struct(40.0, 0.01, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0]);
        let mode1 = mode_struct(250.0, 0.02, &[0.0, 0.0, 0.0, 0.0, 0.0, -0.7, 0.0, 0.0, 0.4]);
        let modal_result = modal_result_with_modes(vec![mode0, mode1]);

        let forcing = forcing_history(vec![step_force("tip", [0.0, 0.0, 1.0], 10.0, 0.0)]);

        let (t_start, t_end, dt) = (0.0_f64, 0.1_f64, 0.005_f64);
        let value_inputs = vec![
            modal_result,
            forcing,
            time_scalar(t_start),
            time_scalar(t_end),
            time_scalar(dt),
        ];

        let outcome = solve_transient_response_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let ComputeOutcome::Completed {
            result,
            diagnostics,
            ..
        } = outcome
        else {
            panic!("expected a Completed outcome");
        };
        // The happy path (non-empty forcing) emits no Error diagnostics.
        assert!(
            !diagnostics.iter().any(|d| d.severity == Severity::Error),
            "happy-path transient_response must not emit Error diagnostics; got {diagnostics:?}",
        );

        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!("expected a DisplacementTimeHistory StructureInstance; got {other:?}"),
        };
        assert_eq!(data.type_name, "DisplacementTimeHistory");

        let n_times = uniform_time_grid(t_start, t_end, dt).len();
        assert!(
            n_times > 1,
            "fixture grid must have > 1 sample (got {n_times})"
        );

        // t_samples: one finite Time scalar per grid point.
        match data.fields.get("t_samples") {
            Some(Value::List(ts)) => {
                assert_eq!(
                    ts.len(),
                    n_times,
                    "t_samples length must equal the grid count"
                );
                assert!(
                    ts.iter().all(|v| si_of(v).is_finite()),
                    "every t_sample must be finite",
                );
            }
            other => panic!("t_samples must be a Value::List; got {other:?}"),
        }

        // mode_coords: outer length == n_modes, each inner length == n_times, finite.
        match data.fields.get("mode_coords") {
            Some(Value::List(modes)) => {
                assert_eq!(
                    modes.len(),
                    2,
                    "mode_coords outer length must equal n_modes"
                );
                for (i, coords) in modes.iter().enumerate() {
                    match coords {
                        Value::List(series) => {
                            assert_eq!(
                                series.len(),
                                n_times,
                                "mode_coords[{i}] inner length must equal n_times",
                            );
                            assert!(
                                series.iter().all(|v| si_of(v).is_finite()),
                                "mode_coords[{i}] must be all finite",
                            );
                        }
                        other => panic!("mode_coords[{i}] must be a Value::List; got {other:?}"),
                    }
                }
            }
            other => panic!("mode_coords must be a Value::List; got {other:?}"),
        }

        // modal_result echoed: a ModalResult StructureInstance with the 2 modes.
        match data.fields.get("modal_result") {
            Some(Value::StructureInstance(mr)) => {
                assert_eq!(mr.type_name, "ModalResult", "echoed modal_result type");
                match mr.fields.get("modes") {
                    Some(Value::List(m)) => {
                        assert_eq!(
                            m.len(),
                            2,
                            "echoed modal_result must carry the 2 input modes"
                        )
                    }
                    other => panic!("echoed modal_result.modes must be a List; got {other:?}"),
                }
            }
            other => {
                panic!("modal_result must echo a ModalResult StructureInstance; got {other:?}")
            }
        }
    }

    /// step-13 (RED → GREEN in step-14): the `transient_response` trampoline's
    /// empty-forcing guard fires `E_TransientForcingMissing`.
    ///
    /// A `ForcingTimeHistory` whose `sources` list is empty is built directly
    /// (bypassing the `.ri` ctor's `sources.count > 0` constraint, which would
    /// otherwise reject it at construction). Even with a well-formed 2-mode
    /// ModalResult and a valid (non-empty) time grid, an empty forcing carries no
    /// load to project, so the trampoline must short-circuit to a *flagged*
    /// degenerate result rather than silently integrate a zero forcing.
    ///
    /// Assert the returned `Completed` outcome carries:
    ///   - an `Error`-severity diagnostic whose message contains
    ///     `"E_TransientForcingMissing"`, and
    ///   - a degenerate `DisplacementTimeHistory` with empty `t_samples` and
    ///     empty `mode_coords` (no transient was integrated).
    ///
    /// RED: step-12 integrates the zero forcing over the valid grid and returns a
    /// non-empty, un-flagged history (n_times `t_samples`, n_modes `mode_coords`),
    /// so both the diagnostic and the emptiness assertions fail.
    #[test]
    fn transient_response_empty_forcing_emits_forcing_missing() {
        // A well-formed 2-mode ModalResult — only the forcing is degenerate, so the
        // guard (not a missing modal result) must be what fires.
        let mode0 = mode_struct(40.0, 0.01, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0]);
        let mode1 = mode_struct(250.0, 0.02, &[0.0, 0.0, 0.0, 0.0, 0.0, -0.7, 0.0, 0.0, 0.4]);
        let modal_result = modal_result_with_modes(vec![mode0, mode1]);

        // Empty sources, built directly — bypasses the ForcingTimeHistory ctor's
        // `sources.count > 0` constraint (an e2e cannot reach the trampoline here).
        let forcing = forcing_history(vec![]);

        // A valid, non-empty grid: the empty-grid floor must NOT be what fires, so
        // this test isolates the forcing guard specifically.
        let (t_start, t_end, dt) = (0.0_f64, 0.1_f64, 0.005_f64);
        assert!(
            uniform_time_grid(t_start, t_end, dt).len() > 1,
            "fixture grid must be non-empty so the empty-grid floor does not mask the forcing guard",
        );

        let value_inputs = vec![
            modal_result,
            forcing,
            time_scalar(t_start),
            time_scalar(t_end),
            time_scalar(dt),
        ];

        let outcome = solve_transient_response_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let ComputeOutcome::Completed {
            result,
            diagnostics,
            ..
        } = outcome
        else {
            panic!("expected a Completed outcome");
        };

        // (a) an Error diagnostic identifies the missing-forcing condition.
        let has_err = diagnostics.iter().any(|d| {
            d.severity == Severity::Error && d.message.contains("E_TransientForcingMissing")
        });
        assert!(
            has_err,
            "expected an Error containing \"E_TransientForcingMissing\"; got {diagnostics:?}",
        );

        // (b) the result is a degenerate DisplacementTimeHistory: empty t_samples
        //     and empty mode_coords (no transient was integrated).
        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!("expected a DisplacementTimeHistory StructureInstance; got {other:?}"),
        };
        assert_eq!(data.type_name, "DisplacementTimeHistory");
        match data.fields.get("t_samples") {
            Some(Value::List(ts)) => assert!(
                ts.is_empty(),
                "degenerate t_samples must be empty; got {} samples",
                ts.len(),
            ),
            other => panic!("t_samples must be a Value::List; got {other:?}"),
        }
        match data.fields.get("mode_coords") {
            Some(Value::List(mc)) => assert!(
                mc.is_empty(),
                "degenerate mode_coords must be empty; got {} modes",
                mc.len(),
            ),
            other => panic!("mode_coords must be a Value::List; got {other:?}"),
        }
    }

    /// Amendment (reviewer suggestion 3): a degenerate transient time grid
    /// (`dt ≤ 0` or `t_end < t_start` → no timesteps) is FLAGGED, not silent.
    ///
    /// With a well-formed 2-mode ModalResult and a non-empty forcing (so the
    /// empty-forcing guard does not fire first), a malformed `(t_start, t_end,
    /// dt)` must short-circuit to a *flagged* degenerate history: an `Error`
    /// diagnostic containing `"E_TransientTimeGridDegenerate"` plus an empty
    /// `DisplacementTimeHistory` — so swapped endpoints / `dt = 0` are observable
    /// rather than silently masked as an empty result.
    #[test]
    fn transient_response_degenerate_grid_is_flagged() {
        let mode0 = mode_struct(40.0, 0.01, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0]);
        let mode1 = mode_struct(250.0, 0.02, &[0.0, 0.0, 0.0, 0.0, 0.0, -0.7, 0.0, 0.0, 0.4]);
        let modal_result = modal_result_with_modes(vec![mode0, mode1]);
        // Non-empty forcing so the E_TransientForcingMissing guard is NOT what fires.
        let forcing = forcing_history(vec![step_force("tip", [0.0, 0.0, 1.0], 10.0, 0.0)]);

        // Two degenerate triples: dt = 0, and swapped endpoints (t_end < t_start);
        // uniform_time_grid returns empty for both.
        for (t_start, t_end, dt) in [(0.0_f64, 0.1_f64, 0.0_f64), (0.1_f64, 0.0_f64, 0.005_f64)] {
            assert!(
                uniform_time_grid(t_start, t_end, dt).is_empty(),
                "fixture ({t_start}, {t_end}, {dt}) must yield an empty grid",
            );
            let value_inputs = vec![
                modal_result.clone(),
                forcing.clone(),
                time_scalar(t_start),
                time_scalar(t_end),
                time_scalar(dt),
            ];
            let outcome = solve_transient_response_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed {
                result,
                diagnostics,
                ..
            } = outcome
            else {
                panic!("expected a Completed outcome");
            };
            assert!(
                diagnostics.iter().any(|d| {
                    d.severity == Severity::Error
                        && d.message.contains("E_TransientTimeGridDegenerate")
                }),
                "degenerate grid ({t_start}, {t_end}, {dt}) must emit an Error \
                 containing \"E_TransientTimeGridDegenerate\"; got {diagnostics:?}",
            );
            let data = match &result {
                Value::StructureInstance(d) => d,
                other => panic!("expected a DisplacementTimeHistory; got {other:?}"),
            };
            match data.fields.get("t_samples") {
                Some(Value::List(ts)) => {
                    assert!(ts.is_empty(), "degenerate grid must yield empty t_samples")
                }
                other => panic!("t_samples must be a Value::List; got {other:?}"),
            }
        }
    }

    /// Task 4131: a missing / degenerate `modal_result` input — either `Value::Undef`
    /// (upstream modal analysis failed) or a well-formed `ModalResult` struct with an
    /// empty `modes` list — is FLAGGED, not silent.
    ///
    /// With a valid non-empty forcing and a valid non-empty time grid (so neither the
    /// empty-forcing nor the degenerate-grid guard can fire), a degenerate
    /// `modal_result` must short-circuit to a *flagged* degenerate history: an `Error`
    /// diagnostic containing `"E_TransientModalResultMissing"` plus an empty
    /// `DisplacementTimeHistory` — so a silently zero-displacement result is never
    /// fabricated by summing over zero modes.
    ///
    /// Both degenerate shapes route through the same
    /// `modal_result_modes(&modal_result).is_empty()` branch.
    ///
    /// RED: the current trampoline loops over zero modes and returns an un-flagged
    /// empty history with NO diagnostic, so assertion (a) fails.
    #[test]
    fn transient_response_missing_modal_result_emits_modal_result_missing() {
        // Non-empty forcing — the empty-forcing guard must NOT fire.
        let forcing = forcing_history(vec![step_force("tip", [0.0, 0.0, 1.0], 10.0, 0.0)]);
        // Valid non-empty grid — the degenerate-grid guard must NOT fire.
        let (t_start, t_end, dt) = (0.0_f64, 0.1_f64, 0.005_f64);
        assert!(
            uniform_time_grid(t_start, t_end, dt).len() > 1,
            "fixture grid must be non-empty so neither the empty-forcing nor the \
             degenerate-grid guard masks the missing-modal-result guard",
        );

        // Four degenerate modal_result shapes: Undef (upstream node errored),
        // a well-formed ModalResult with an empty `modes` list, a ModalResult
        // whose `modes` field is absent, and a non-ModalResult struct. All four
        // route through the same `modal_result_modes(&modal_result).is_empty()`
        // branch and must emit the same E_TransientModalResultMissing diagnostic.
        let modal_result_no_modes_field = struct_instance(
            "ModalResult",
            vec![("part".to_string(), Value::String(String::new()))],
        );
        let non_modal_result_struct = struct_instance(
            "SomeOtherStruct",
            vec![("modes".to_string(), Value::List(vec![]))],
        );
        for (label, modal_result) in [
            ("Value::Undef", Value::Undef),
            (
                "modal_result_with_modes(vec![])",
                modal_result_with_modes(vec![]),
            ),
            (
                "ModalResult without modes field",
                modal_result_no_modes_field,
            ),
            ("non-ModalResult struct", non_modal_result_struct),
        ] {
            let value_inputs = vec![
                modal_result,
                forcing.clone(),
                time_scalar(t_start),
                time_scalar(t_end),
                time_scalar(dt),
            ];
            let outcome = solve_transient_response_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed {
                result,
                diagnostics,
                ..
            } = outcome
            else {
                panic!("[{label}] expected a Completed outcome");
            };

            // (a) an Error diagnostic identifies the missing-modal-result condition.
            let has_err = diagnostics.iter().any(|d| {
                d.severity == Severity::Error && d.message.contains("E_TransientModalResultMissing")
            });
            assert!(
                has_err,
                "[{label}] expected an Error containing \"E_TransientModalResultMissing\"; \
                 got {diagnostics:?}",
            );

            // (b) the result is a degenerate DisplacementTimeHistory: empty t_samples
            //     and empty mode_coords (no transient was integrated).
            let data = match &result {
                Value::StructureInstance(d) => d,
                other => panic!(
                    "[{label}] expected a DisplacementTimeHistory StructureInstance; \
                     got {other:?}"
                ),
            };
            assert_eq!(data.type_name, "DisplacementTimeHistory");
            match data.fields.get("t_samples") {
                Some(Value::List(ts)) => assert!(
                    ts.is_empty(),
                    "[{label}] degenerate t_samples must be empty; got {} samples",
                    ts.len(),
                ),
                other => panic!("[{label}] t_samples must be a Value::List; got {other:?}"),
            }
            match data.fields.get("mode_coords") {
                Some(Value::List(mc)) => assert!(
                    mc.is_empty(),
                    "[{label}] degenerate mode_coords must be empty; got {} modes",
                    mc.len(),
                ),
                other => {
                    panic!("[{label}] mode_coords must be a Value::List; got {other:?}")
                }
            }
        }
    }

    /// The 2-mode, 3-node `displacement_at` reconstruction fixture, shared by
    /// `displacement_at_reconstructs_phi_projected_series` and
    /// `displacement_at_series_entries_are_length_dimensioned`.
    ///
    /// Extracted so the mode shapes, the modal-coordinate series and the
    /// hand-derived projection coefficients exist exactly ONCE. As two
    /// copy-pasted fixtures they could be retuned in one test and not the other,
    /// leaving the second asserting stale magnitudes while its own docs claimed
    /// to re-verify "the same closed-form Φ-projection" as the first.
    ///
    /// Node layout: `MODE0_SHAPE` / `MODE1_SHAPE` are full-DOF flat xyz triples
    /// (3·n_nodes = 9 ⇒ 3 nodes). Node 2 carries the largest ‖Φ₀‖ and is
    /// therefore the fundamental antinode a NON-numeric location resolves to;
    /// node 1 is a distinct, lower-deflection node. So querying "1" and "tip"
    /// resolves to different nodes and must yield different series.
    struct TwoModeTipFixture {
        /// The `DisplacementTimeHistory` to feed `displacement_at_trampoline`.
        history: Value,
        /// ξ₀(tⱼ) — mode-0 modal coordinates, one entry per timestep.
        mc0: Vec<f64>,
        /// ξ₁(tⱼ) — mode-1 modal coordinates, one entry per timestep.
        mc1: Vec<f64>,
        /// Timestep count (= `t_samples.len()` = each `mcᵢ.len()`).
        n_times: usize,
    }

    impl TwoModeTipFixture {
        /// Full-DOF mode shapes: flat xyz per node, 3 nodes each.
        const MODE0_SHAPE: [f64; 9] = [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0];
        const MODE1_SHAPE: [f64; 9] = [0.0, 0.0, 0.0, 0.0, 0.0, -0.7, 0.0, 0.0, 0.4];

        /// The query direction ẑ — the bending axis.
        const DIR: [f64; 3] = [0.0, 0.0, 1.0];

        /// Projection coefficients (Φ₀[node]·ẑ, Φ₁[node]·ẑ) at node 1 — the
        /// explicit numeric-index case.
        const NODE1_COEFFS: (f64, f64) = (0.5, -0.7);
        /// The same at node 2, the fundamental antinode a non-numeric location
        /// resolves to.
        const ANTINODE_COEFFS: (f64, f64) = (1.0, 0.4);

        /// The z component of a full-DOF flat-xyz `shape` at `node`.
        fn z_at(shape: &[f64; 9], node: usize) -> f64 {
            shape[node * 3 + 2]
        }

        fn new() -> Self {
            let mode0 = mode_struct(40.0, 0.01, &Self::MODE0_SHAPE);
            let mode1 = mode_struct(250.0, 0.02, &Self::MODE1_SHAPE);
            let modal_result = modal_result_with_modes(vec![mode0, mode1]);

            let mc0 = vec![1.0, 2.0, 3.0, 4.0];
            let mc1 = vec![0.1, 0.2, 0.3, 0.4];
            let t_samples_s = [0.0, 0.01, 0.02, 0.03];
            let history =
                displacement_history(modal_result, &t_samples_s, &[mc0.clone(), mc1.clone()]);

            // The coefficients above are hand-derived from the shape arrays; pin
            // that derivation here so retuning a shape cannot silently leave the
            // coefficients — and with them BOTH tests' expectations — describing
            // the old fixture. `direction` is ẑ, so the projection Φᵢ[node]·ẑ is
            // exactly each shape's z component at that node.
            assert_eq!(
                Self::NODE1_COEFFS,
                (
                    Self::z_at(&Self::MODE0_SHAPE, 1),
                    Self::z_at(&Self::MODE1_SHAPE, 1)
                ),
                "NODE1_COEFFS must stay the z components of each mode shape at node 1"
            );
            assert_eq!(
                Self::ANTINODE_COEFFS,
                (
                    Self::z_at(&Self::MODE0_SHAPE, 2),
                    Self::z_at(&Self::MODE1_SHAPE, 2)
                ),
                "ANTINODE_COEFFS must stay the z components of each mode shape at node 2"
            );

            // Node 2 must genuinely be the fundamental antinode (max ‖Φ₀‖), or
            // the "tip" cases below would silently resolve elsewhere.
            let phi0_z = |node| Self::z_at(&Self::MODE0_SHAPE, node).abs();
            assert!(
                phi0_z(2) > phi0_z(0) && phi0_z(2) > phi0_z(1),
                "node 2 must be the strict max-‖Φ₀‖ antinode"
            );

            Self {
                history,
                mc0,
                mc1,
                n_times: t_samples_s.len(),
            }
        }

        /// The closed-form expectation u[j] = c0·mc0[j] + c1·mc1[j] — the same
        /// mode-order summation `reconstruct_series` performs, over the same
        /// coordinates, in the same order.
        fn expected_series(&self, (c0, c1): (f64, f64)) -> Vec<f64> {
            (0..self.n_times)
                .map(|j| c0 * self.mc0[j] + c1 * self.mc1[j])
                .collect()
        }
    }

    /// step-15 (RED → GREEN in step-16): `displacement_at` reconstructs the exact
    /// Φ-projected single-location series u(tⱼ) = Σᵢ (Φᵢ[node]·dir)·mode_coords[i][j],
    /// returning a non-Undef `List<Length>` (PRD §5.2) — covering the task's
    /// "displacement_at returns the Φ-projected time history, not Undef" premise.
    ///
    /// A 2-mode DisplacementTimeHistory with known per-node Φ shapes and known
    /// mode_coords is queried along Z (the bending axis) at two locations:
    ///   - a NUMERIC "1" → explicit node index 1, and
    ///   - a NON-NUMERIC "tip" → the fundamental antinode (node 2, max ‖Φ₀‖).
    ///
    /// Each returns a finite `List<Length>` of length n_times equal to the
    /// closed-form reconstruction. The two cases resolve to DIFFERENT nodes
    /// (1 vs 2) and so yield different series — proving the resolver discriminates
    /// explicit-index from antinode.
    ///
    /// RED: the step-10 stub returns an empty list (length 0, not n_times).
    #[test]
    fn displacement_at_reconstructs_phi_projected_series() {
        let fx = TwoModeTipFixture::new();
        let n_times = fx.n_times;

        // Invoke the trampoline for `location` and return the List<Length> as
        // Vec<f64> of SI metres.
        let query = |location: &str| -> Vec<f64> {
            let value_inputs = vec![
                fx.history.clone(),
                Value::String(location.to_string()),
                vec3_value(TwoModeTipFixture::DIR),
            ];
            let outcome = displacement_at_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed {
                result,
                diagnostics,
                ..
            } = outcome
            else {
                panic!("expected a Completed outcome");
            };
            assert!(
                !diagnostics.iter().any(|d| d.severity == Severity::Error),
                "displacement_at must not emit Error diagnostics; got {diagnostics:?}",
            );
            match result {
                Value::List(items) => {
                    assert!(
                        !items.is_empty(),
                        "displacement_at must not return an empty list"
                    );
                    assert_eq!(items.len(), n_times, "series length must equal n_times");
                    assert!(
                        items.iter().map(si_of).all(f64::is_finite),
                        "every reconstructed sample must be finite",
                    );
                    items.iter().map(si_of).collect()
                }
                other => panic!("displacement_at must return a Value::List; got {other:?}"),
            }
        };

        // Case A — numeric "1" → node 1: c0 = Φ₀[1]·ẑ = 0.5, c1 = Φ₁[1]·ẑ = -0.7.
        let got_node1 = query("1");
        let want_node1 = fx.expected_series(TwoModeTipFixture::NODE1_COEFFS);
        for (j, (g, w)) in got_node1.iter().zip(want_node1.iter()).enumerate() {
            assert!(
                (g - w).abs() < 1e-12,
                "node-1 series[{j}]: got {g}, want {w}"
            );
        }

        // Case B — non-numeric "tip" → antinode node 2: c0 = Φ₀[2]·ẑ = 1.0,
        // c1 = Φ₁[2]·ẑ = 0.4.
        let got_tip = query("tip");
        let want_tip = fx.expected_series(TwoModeTipFixture::ANTINODE_COEFFS);
        for (j, (g, w)) in got_tip.iter().zip(want_tip.iter()).enumerate() {
            assert!(
                (g - w).abs() < 1e-12,
                "tip (antinode) series[{j}]: got {g}, want {w}"
            );
        }

        // The two locations resolve to different nodes → observably different series.
        assert_ne!(
            got_node1, got_tip,
            "numeric index and antinode must resolve distinctly"
        );
    }

    /// Every entry of the emitted series must be a LENGTH-dimensioned
    /// `Value::Scalar`, not a bare `Value::Real` (#6094) — the runtime half of
    /// the `-> List<Length>` declaration whose derivation lives at
    /// `reify-compiler/stdlib/modal_analysis.ri` :: `displacement_at`.
    ///
    /// Why this cannot be folded into the compile-side pin
    /// (`reify-compiler/tests/harness_mechanics/modal_analysis_stdlib_compile.rs`): the `.ri`
    /// declared return type and the trampoline's emitted `Value` are checked
    /// NOWHERE against each other. `ComputeNodeData` carries no type slot,
    /// `ComputeOutcome::Completed` carries an untyped `Value`, and no
    /// `FnReturnTypeMismatch` diagnostic exists — return types are deliberately
    /// NOT a dimensional checksum (docs/prds/v0_6/units-physical-constants.md).
    /// So retyping the declaration to `List<Length>` provably cannot green this
    /// test, and vice versa; the two halves must be pinned independently or one
    /// silently drifts, which is how the original `List<Real>`/`Value::Real`
    /// pair arose.
    ///
    /// The magnitudes are re-asserted against the same closed-form Φ-projection
    /// as the neighbouring `displacement_at_reconstructs_phi_projected_series`,
    /// so the dimension change is proven not to have perturbed the values: SI
    /// base unit for LENGTH is metres and `reconstruct_series` already produces
    /// metres, making this a pure re-wrap with no numeric conversion. "The same"
    /// is literal, not a claim: both tests read `TwoModeTipFixture`, so neither
    /// can be retuned without the other following.
    #[test]
    fn displacement_at_series_entries_are_length_dimensioned() {
        let fx = TwoModeTipFixture::new();

        // Non-numeric "tip" → antinode node 2: c0 = Φ₀[2]·ẑ = 1.0, c1 = Φ₁[2]·ẑ = 0.4.
        let value_inputs = vec![
            fx.history.clone(),
            Value::String("tip".to_string()),
            vec3_value(TwoModeTipFixture::DIR),
        ];
        let outcome = displacement_at_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let ComputeOutcome::Completed { result, .. } = outcome else {
            panic!("expected a Completed outcome");
        };

        let Value::List(items) = result else {
            panic!("displacement_at must return a Value::List; got {result:?}");
        };

        // Non-vacuity guard: an empty list would make the per-entry loop below
        // pass trivially.
        assert!(
            !items.is_empty(),
            "displacement_at must not return an empty list"
        );
        assert_eq!(items.len(), fx.n_times, "series length must equal n_times");

        // u[j] = c0·mc0[j] + c1·mc1[j] — the same summation `reconstruct_series`
        // does, read off the SHARED fixture so it cannot drift from the sibling
        // test's expectation.
        let want = fx.expected_series(TwoModeTipFixture::ANTINODE_COEFFS);

        for (j, item) in items.iter().enumerate() {
            let Value::Scalar {
                si_value,
                dimension,
            } = item
            else {
                panic!(
                    "series[{j}] must be a Length-dimensioned Value::Scalar, not a bare \
                     Real (#6094; derivation at stdlib/modal_analysis.ri :: \
                     displacement_at); got {item:?}"
                );
            };
            assert_eq!(
                *dimension,
                DimensionVector::LENGTH,
                "series[{j}] must carry the LENGTH dimension; got {dimension:?}"
            );
            assert!(
                (si_value - want[j]).abs() < 1e-12,
                "series[{j}] magnitude must be unperturbed by the re-wrap: got \
                 {si_value} m, want {} m",
                want[j]
            );
        }
    }

    /// Amendment (reviewer suggestion 4): pin the out-of-range numeric-index
    /// clamp as an intentional contract — an explicit index past the last node
    /// resolves to the last node (not an error, not node 0). Geometry-free
    /// resolution has no node table to reject against; this test makes the clamp
    /// a deliberate contract rather than incidental behavior.
    #[test]
    fn resolve_location_node_clamps_out_of_range_index() {
        // 3-node fundamental shape; node 2 is the antinode (max ‖Φ₀‖).
        let shape = [[0.0, 0.0, 0.0], [0.0, 0.0, 0.5], [0.0, 0.0, 1.0]];

        // In-range explicit indices map verbatim.
        assert_eq!(resolve_location_node("0", &shape), 0);
        assert_eq!(resolve_location_node("1", &shape), 1);
        assert_eq!(resolve_location_node("2", &shape), 2);

        // Out-of-range explicit indices clamp to the last node (n_nodes − 1 = 2).
        assert_eq!(
            resolve_location_node("3", &shape),
            2,
            "index just past the end clamps"
        );
        assert_eq!(
            resolve_location_node("99", &shape),
            2,
            "far out-of-range clamps"
        );

        // A non-numeric string resolves to the antinode (node 2 here), not the clamp path.
        assert_eq!(resolve_location_node("tip", &shape), 2);

        // Empty shape: the saturating clamp floor is 0 (no panic / underflow).
        assert_eq!(
            resolve_location_node("5", &[]),
            0,
            "empty shape clamps to 0 without panic"
        );
    }

    // ── task λ: run_transient_response cache-hit tests (RED → GREEN step-6) ──

    /// Build a `value_inputs` slice for `run_transient_response` / `solve_transient_response_trampoline`:
    /// `[modal_result, forcing, t_start, t_end, dt]`.
    fn transient_inputs(
        modal_result: Value,
        forcing: Value,
        t_start: f64,
        t_end: f64,
        dt: f64,
    ) -> Vec<Value> {
        vec![
            modal_result,
            forcing,
            time_scalar(t_start),
            time_scalar(t_end),
            time_scalar(dt),
        ]
    }

    /// Extract the per-mode `Vec<Vec<f64>>` modal-coordinate matrix from a
    /// `Completed` `DisplacementTimeHistory` outcome.
    fn mode_coords_from_outcome(outcome: &ComputeOutcome) -> Vec<Vec<f64>> {
        let ComputeOutcome::Completed { result, .. } = outcome else {
            panic!("expected Completed outcome");
        };
        match result {
            Value::StructureInstance(d) => match d.fields.get("mode_coords") {
                Some(Value::List(series)) => series.iter().map(si_list).collect(),
                other => panic!("mode_coords must be a Value::List; got {other:?}"),
            },
            other => panic!("expected a DisplacementTimeHistory StructureInstance; got {other:?}"),
        }
    }

    // ── S15 α (task 8674): transient_response / displacement_at decode their numbers ──

    fn length_value(si: f64) -> Value {
        Value::Scalar {
            si_value: si,
            dimension: DimensionVector::LENGTH,
        }
    }

    /// `value`, a StructureInstance, with field `key` set to `field`, or
    /// removed when `field` is `None`.
    fn with_field(value: Value, key: &str, field: Option<Value>) -> Value {
        let Value::StructureInstance(mut data) = value else {
            panic!("with_field edits a StructureInstance");
        };
        match field {
            Some(field) => data.fields.insert(key.to_string(), field),
            None => data.fields.remove(&key.to_string()),
        }
        Value::StructureInstance(data)
    }

    /// The two-mode tip transient's well-formed inputs, with mode 0 passed
    /// through `edit_mode0`.
    fn tip_transient_inputs(edit_mode0: impl FnOnce(Value) -> Value) -> Vec<Value> {
        let mode0 = mode_struct(40.0, 0.01, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0]);
        let mode1 = mode_struct(250.0, 0.02, &[0.0, 0.0, 0.0, 0.0, 0.0, -0.7, 0.0, 0.0, 0.4]);
        transient_inputs(
            modal_result_with_modes(vec![edit_mode0(mode0), mode1]),
            forcing_history(vec![step_force("tip", [0.0, 0.0, 1.0], 10.0, 0.0)]),
            0.0,
            0.1,
            0.005,
        )
    }

    fn run_transient(inputs: &[Value]) -> ComputeOutcome {
        solve_transient_response_trampoline(
            inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        )
    }

    fn run_displacement_at(inputs: &[Value]) -> ComputeOutcome {
        displacement_at_trampoline(inputs, &[], &Value::Undef, None, &CancellationHandle::new())
    }

    fn assert_fails_quietly(outcome: &ComputeOutcome, what: &str) {
        match outcome {
            ComputeOutcome::Failed {
                diagnostics,
                structured_detail,
            } => {
                assert!(diagnostics.is_empty(), "{what}: {diagnostics:?}");
                assert!(structured_detail.is_empty(), "{what}");
            }
            other => panic!("{what} must fail quietly, got {other:?}"),
        }
    }

    /// `t_start`, `t_end` and `dt` read through `time_spec`: a Length is
    /// rejected naming the arg, and an unresolved `dt` fails quietly rather
    /// than reading as 0 s.
    #[test]
    fn transient_response_reads_its_time_parameters_as_times() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        for (index, arg) in [(2, "t_start"), (3, "t_end"), (4, "dt")] {
            let mut inputs = tip_transient_inputs(|mode| mode);
            inputs[index] = length_value(0.01);
            assert_one_coded_error(
                &run_transient(&inputs),
                reify_core::DiagnosticCode::DimensionedArgRejected,
                &format!("transient_response: {arg} argument expects Time"),
            );
        }
        let mut inputs = tip_transient_inputs(|mode| mode);
        inputs[4] = Value::Undef;
        assert_fails_quietly(&run_transient(&inputs), "an Undef dt");
    }

    /// Each `Mode` of the echoed ModalResult reads through its declared
    /// types: `frequency : Frequency`, `shape : List<Vector3<Real>>`,
    /// `damping_ratio : Real`.
    #[test]
    fn transient_response_reads_each_mode_through_its_declared_types() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        use reify_core::DiagnosticCode::{ComputeInputMalformed, DimensionedArgRejected};

        let frequency = run_transient(&tip_transient_inputs(|mode| {
            with_field(mode, "frequency", Some(length_value(40.0)))
        }));
        assert_one_coded_error(
            &frequency,
            DimensionedArgRejected,
            "transient_response: Mode.frequency argument expects Frequency",
        );

        let length_shape = Value::List(vec![
            vec3_value([0.0; 3]),
            vec3_value([0.0, 0.0, 0.5]),
            Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), length_value(1.0)]),
        ]);
        let shape = run_transient(&tip_transient_inputs(|mode| {
            with_field(mode, "shape", Some(length_shape))
        }));
        assert_one_coded_error(
            &shape,
            DimensionedArgRejected,
            "transient_response: Mode.shape argument expects Real",
        );

        let no_damping_ratio = run_transient(&tip_transient_inputs(|mode| {
            with_field(mode, "damping_ratio", None)
        }));
        assert_one_coded_error(
            &no_damping_ratio,
            ComputeInputMalformed,
            "Mode.damping_ratio",
        );
    }

    /// `displacement_at` reads its direction as a dimensionless Vector3 (an
    /// absent one is malformed, not the zero vector) and each stored modal
    /// coordinate as a dimensionless number.
    #[test]
    fn displacement_at_reads_its_direction_and_coordinates_as_dimensionless() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        use reify_core::DiagnosticCode::{ComputeInputMalformed, DimensionedArgRejected};
        let fx = TwoModeTipFixture::new();
        let tip = Value::String("tip".to_string());

        let length_direction =
            Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), length_value(1.0)]);
        assert_one_coded_error(
            &run_displacement_at(&[fx.history.clone(), tip.clone(), length_direction]),
            DimensionedArgRejected,
            "displacement_at: direction argument expects Real",
        );

        assert_one_coded_error(
            &run_displacement_at(&[fx.history.clone(), tip.clone()]),
            ComputeInputMalformed,
            "direction",
        );

        let length_coords = Value::List(vec![
            Value::List(vec![Value::Real(1.0), length_value(2.0)]),
            Value::List(vec![Value::Real(0.1), Value::Real(0.2)]),
        ]);
        let history = with_field(fx.history.clone(), "mode_coords", Some(length_coords));
        assert_one_coded_error(
            &run_displacement_at(&[history, tip, vec3_value(TwoModeTipFixture::DIR)]),
            DimensionedArgRejected,
            "displacement_at: DisplacementTimeHistory.mode_coords argument expects Real",
        );
    }

    // ── S15 α (task 8674): forcing sources decode through their declared types ──

    fn dimensioned(si_value: f64, dimension: DimensionVector) -> Value {
        Value::Scalar {
            si_value,
            dimension,
        }
    }

    /// A `type_name` forcing source at the tip along ẑ, carrying `fields`.
    fn tip_source(type_name: &str, fields: Vec<(&str, Value)>) -> Value {
        let mut all = vec![
            ("at".to_string(), Value::String("tip".to_string())),
            ("direction".to_string(), vec3_value([0.0, 0.0, 1.0])),
        ];
        all.extend(fields.into_iter().map(|(key, v)| (key.to_string(), v)));
        struct_instance(type_name, all)
    }

    /// One well-formed source of each ForcingFunction conformer, in the order
    /// StepForce, HarmonicForce, ImpulseForce, SampledForce.
    fn every_forcing_kind() -> Vec<Value> {
        let force = |n| dimensioned(n, DimensionVector::FORCE);
        vec![
            tip_source(
                "StepForce",
                vec![("magnitude", force(10.0)), ("start_time", time_scalar(0.0))],
            ),
            tip_source(
                "HarmonicForce",
                vec![
                    ("amplitude", force(5.0)),
                    ("frequency", dimensioned(30.0, DimensionVector::FREQUENCY)),
                    ("phase", dimensioned(0.0, DimensionVector::ANGLE)),
                ],
            ),
            tip_source(
                "ImpulseForce",
                vec![
                    ("impulse", dimensioned(0.1, DimensionVector::IMPULSE)),
                    ("time", time_scalar(0.02)),
                ],
            ),
            tip_source(
                "SampledForce",
                vec![
                    (
                        "time_samples",
                        Value::List(vec![time_scalar(0.0), time_scalar(0.05), time_scalar(0.1)]),
                    ),
                    (
                        "force_samples",
                        Value::List(vec![force(0.0), force(3.0), force(0.0)]),
                    ),
                ],
            ),
        ]
    }

    fn run_transient_with_sources(sources: Vec<Value>) -> ComputeOutcome {
        let mut inputs = tip_transient_inputs(|mode| mode);
        inputs[1] = forcing_history(sources);
        run_transient(&inputs)
    }

    /// [`every_forcing_kind`] with the source at `index` passed through `edit`.
    fn run_with_edited_source(index: usize, edit: impl FnOnce(Value) -> Value) -> ComputeOutcome {
        let mut sources = every_forcing_kind();
        let source = sources.remove(index);
        sources.insert(index, edit(source));
        run_transient_with_sources(sources)
    }

    /// Each forcing field reads through the spec its declaration names, and a
    /// field the spec refuses fails the solve naming `<Type>.<field>`.
    #[test]
    fn transient_response_reads_each_forcing_field_through_its_declared_type() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        use reify_core::DiagnosticCode::{ComputeInputMalformed, DimensionedArgRejected};

        let baseline = run_transient_with_sources(every_forcing_kind());
        assert!(
            matches!(&baseline, ComputeOutcome::Completed { diagnostics, .. } if diagnostics.is_empty()),
            "every well-formed forcing kind must Complete cleanly, got {baseline:?}"
        );

        let length = dimensioned(1.0, DimensionVector::LENGTH);
        let refusals = [
            (
                0,
                "magnitude",
                length.clone(),
                "StepForce.magnitude argument expects Force",
            ),
            (
                1,
                "phase",
                Value::Real(0.5),
                "HarmonicForce.phase argument expects Angle",
            ),
            (
                2,
                "impulse",
                dimensioned(0.1, DimensionVector::FORCE),
                "ImpulseForce.impulse argument expects Impulse",
            ),
            (
                3,
                "force_samples",
                Value::List(vec![
                    dimensioned(0.0, DimensionVector::FORCE),
                    length.clone(),
                ]),
                "SampledForce.force_samples argument expects Force",
            ),
            (
                0,
                "direction",
                Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), length.clone()]),
                "StepForce.direction argument expects Real",
            ),
        ];
        for (index, key, refused, path) in refusals {
            assert_one_coded_error(
                &run_with_edited_source(index, |source| with_field(source, key, Some(refused))),
                DimensionedArgRejected,
                &format!("transient_response: {path}"),
            );
        }

        assert_one_coded_error(
            &run_with_edited_source(0, |source| with_field(source, "magnitude", None)),
            ComputeInputMalformed,
            "StepForce.magnitude",
        );
    }

    /// One refusal rule: a value its spec refuses is coded alike whether it
    /// sits in a scalar field, a list entry or a vector component.
    #[test]
    fn transient_response_codes_one_refusal_alike_at_a_field_an_entry_and_a_component() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        let force = |n| dimensioned(n, DimensionVector::FORCE);
        let refusals = [
            (
                0,
                "magnitude",
                Value::Real(1.0),
                "StepForce.magnitude argument expects Force",
            ),
            (
                3,
                "force_samples",
                Value::List(vec![force(0.0), Value::Real(3.0), force(0.0)]),
                "SampledForce.force_samples argument expects Force",
            ),
            (
                0,
                "direction",
                Value::Vector(vec![
                    Value::Real(0.0),
                    Value::String("up".to_string()),
                    Value::Real(1.0),
                ]),
                "StepForce.direction argument expects Real",
            ),
        ];
        for (index, key, refused, path) in refusals {
            assert_one_coded_error(
                &run_with_edited_source(index, |source| with_field(source, key, Some(refused))),
                reify_core::DiagnosticCode::DimensionedArgRejected,
                &format!("transient_response: {path}"),
            );
        }
    }

    /// A conformer the trampoline has no sampler for fails the solve naming
    /// its type, instead of contributing a silent zero force.
    #[test]
    fn transient_response_refuses_an_unsupported_forcing_kind() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        let my_force = tip_source("MyForce", vec![("magnitude", Value::Real(1.0))]);
        assert_one_coded_error(
            &run_with_edited_source(0, |_| my_force),
            reify_core::DiagnosticCode::FeaLoadKindUnsupported,
            "MyForce",
        );
    }

    // ── S15 α (task 8674): damping and reference_direction decode ──

    /// A free-vibration solve of the [`modal_inputs`] beam with `material` and,
    /// when given, `damping` as `ModalOptions.damping`.
    fn run_free_vibration_damped(material: Value, damping: Option<Value>) -> ComputeOutcome {
        let mut inputs = modal_inputs(0.5, 0.05, 0.05, STEEL_DENSITY, 2, None);
        inputs[0] = material;
        if let Some(damping) = damping {
            inputs[4] = with_field(inputs[4].clone(), "damping", Some(damping));
        }
        solve_modal_analysis_trampoline(
            &inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        )
    }

    fn material_damping() -> Option<Value> {
        Some(struct_instance("MaterialDamping", vec![]))
    }

    /// One refusal rule (esc-5791-3): a loss factor the dimensionless spec
    /// refuses is a refused input naming `Damped.loss_factor`, not a material
    /// that does not conform to `Damped`.
    #[test]
    fn material_damping_refuses_a_loss_factor_the_spec_refuses() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        for refused in [
            dimensioned(0.02, DimensionVector::PRESSURE),
            Value::String("0.02".to_string()),
        ] {
            let material = with_field(damped_material(0.0006), "loss_factor", Some(refused));
            assert_one_coded_error(
                &run_free_vibration_damped(material, material_damping()),
                reify_core::DiagnosticCode::DimensionedArgRejected,
                "modal_analysis: Damped.loss_factor argument expects Real",
            );
        }
    }

    /// An absent loss factor, and an accepted but negative or non-finite one,
    /// still mean the material carries no usable η.
    #[test]
    fn material_damping_still_reports_an_unusable_loss_factor_as_not_damped() {
        for material in [
            material_with_density(Some(STEEL_DENSITY)),
            damped_material(-0.5),
            damped_material(f64::NAN),
        ] {
            let outcome = run_free_vibration_damped(material, material_damping());
            let ComputeOutcome::Completed { diagnostics, .. } = &outcome else {
                panic!("the not-damped rejection Completes degenerate, got {outcome:?}");
            };
            assert!(
                diagnostics.iter().any(|d| d.severity == Severity::Error
                    && d.message.contains("E_ModalDampingMaterialNotDamped")),
                "{diagnostics:?}"
            );
        }
    }

    /// The Rayleigh coefficients read through their declared specs, under the
    /// transitional bare rule: a wrong dimension is refused by both producers
    /// that classify the descriptor, and a missing coefficient is malformed.
    #[test]
    fn rayleigh_coefficients_decode_in_both_modal_producers() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        use reify_core::DiagnosticCode::{ComputeInputMalformed, DimensionedArgRejected};
        let length_alpha = with_field(
            rayleigh_damping(0.5, 1e-6),
            "alpha",
            Some(length_value(0.5)),
        );

        assert_one_coded_error(
            &run_free_vibration_damped(
                material_with_density(Some(STEEL_DENSITY)),
                Some(length_alpha.clone()),
            ),
            DimensionedArgRejected,
            "modal_analysis: RayleighDamping.alpha argument expects Frequency",
        );

        let mechanism = solve_mechanism_modal_trampoline(
            &[
                one_body_mechanism(mass_props_solid(0.5), flexure_joint(1_000.0)),
                modal_options(vec![("damping".to_string(), length_alpha)]),
            ],
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        assert_one_coded_error(
            &mechanism,
            DimensionedArgRejected,
            "mechanism_modal_analysis: RayleighDamping.alpha argument expects Frequency",
        );

        let no_beta = with_field(rayleigh_damping(0.5, 1e-6), "beta", None);
        assert_one_coded_error(
            &run_free_vibration_damped(material_with_density(Some(STEEL_DENSITY)), Some(no_beta)),
            ComputeInputMalformed,
            "RayleighDamping.beta",
        );
    }

    /// `ModalOptions.reference_direction` components are dimensionless.
    #[test]
    fn free_vibration_refuses_a_dimensioned_reference_direction() {
        use crate::compute_targets::stdlib_inputs::test_support::assert_one_coded_error;
        let mut inputs = modal_inputs(0.5, 0.05, 0.05, STEEL_DENSITY, 2, None);
        let length_direction =
            Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), length_value(1.0)]);
        inputs[4] = with_field(
            inputs[4].clone(),
            "reference_direction",
            Some(length_direction),
        );
        assert_one_coded_error(
            &solve_modal_analysis_trampoline(
                &inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            ),
            reify_core::DiagnosticCode::DimensionedArgRejected,
            "modal_analysis: ModalOptions.reference_direction argument expects Real",
        );
    }

    /// B6, loads stay quiet: an unresolved forcing field contributes no force
    /// and no diagnostic, exactly as if the source were absent.
    #[test]
    fn an_unresolved_forcing_field_contributes_no_force_quietly() {
        let mut with_undef = every_forcing_kind();
        with_undef[0] = with_field(with_undef[0].clone(), "magnitude", Some(Value::Undef));
        let quiet = run_transient_with_sources(with_undef);
        let ComputeOutcome::Completed { diagnostics, .. } = &quiet else {
            panic!("an Undef StepForce.magnitude must Complete, got {quiet:?}");
        };
        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        let without = run_transient_with_sources(every_forcing_kind().split_off(1));
        assert_eq!(
            mode_coords_from_outcome(&quiet),
            mode_coords_from_outcome(&without)
        );
    }

    /// step-5λ (RED → GREEN in step-6): cache-hit test for `run_transient_response`.
    ///
    /// (1) Cold call (prior=None) → `reused_setup == false`, Completes, donates a
    ///     `new_warm_state` that `downcast_ref::<TransientCache>()` and whose
    ///     `key.matches` the inputs' `TransientCacheKey`.
    /// (2) Feed that cache back with SAME modal_result + t_range + dt but DIFFERENT
    ///     forcing → `reused_setup == true`, Completes, and the returned `mode_coords`
    ///     DIFFER from the cold call's (the ODE was re-integrated against the new
    ///     forcing) AND are within 1e-12 of a fresh cold run with the same f2 (the
    ///     cached setup produces the correct reference result).
    /// Discrimination: with the F1 cache as prior, (a) different mode `frequency_hz`
    /// → MISS (`reused_setup == false`); (b) different `dt` → MISS; (c) different
    /// `t_end` → MISS.
    ///
    /// RED: `run_transient_response` / `TransientTrampolineRun` / `TransientCache`
    /// are absent — fails to compile.
    #[test]
    fn run_transient_response_caches_and_reuses_setup() {
        // 2-mode ModalResult: 3-node shapes, node 2 is the tip antinode.
        let mode0 = mode_struct(40.0, 0.01, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0]);
        let mode1 = mode_struct(250.0, 0.02, &[0.0, 0.0, 0.0, 0.0, 0.0, -0.7, 0.0, 0.0, 0.4]);
        let modal = modal_result_with_modes(vec![mode0, mode1]);

        let (t_start, t_end, dt) = (0.0_f64, 0.1_f64, 0.005_f64);
        let f1 = forcing_history(vec![step_force("tip", [0.0, 0.0, 1.0], 10.0, 0.0)]);
        let f2 = forcing_history(vec![step_force("tip", [0.0, 0.0, 1.0], 20.0, 0.0)]);

        // ── (1) cold call ──
        let handle = CancellationHandle::new();
        let cold = run_transient_response(
            &transient_inputs(modal.clone(), f1.clone(), t_start, t_end, dt),
            None,
            &handle,
        );
        assert!(
            !cold.reused_setup,
            "cold call (prior=None) must report reused_setup = false"
        );
        let ComputeOutcome::Completed {
            new_warm_state: ref ws1,
            ..
        } = cold.outcome
        else {
            panic!("cold call must Complete; got {:?}", cold.outcome);
        };
        // Donated warm state must be a TransientCache with the correct key.
        let cache1: &TransientCache = ws1
            .as_ref()
            .expect("cold Completed must donate a warm state")
            .downcast_ref::<TransientCache>()
            .expect("donated state must be a TransientCache");
        let expected_key =
            TransientCacheKey::new(t_start, t_end, dt, vec![(40.0, 0.01), (250.0, 0.02)]);
        assert!(
            cache1.key.matches(&expected_key),
            "donated cache key must match (t_start, t_end, dt, modes)",
        );
        let coords_f1 = mode_coords_from_outcome(&cold.outcome);

        // ── (2) warm re-call with different forcing → HIT, different result ──
        let prior = cache1.clone().into_opaque_state().0;
        let warm = run_transient_response(
            &transient_inputs(modal.clone(), f2.clone(), t_start, t_end, dt),
            Some(&prior),
            &handle,
        );
        assert!(
            warm.reused_setup,
            "call with same modal_result/t_range/dt but different forcing must HIT"
        );
        assert!(
            matches!(warm.outcome, ComputeOutcome::Completed { .. }),
            "warm hit must Completed; got {:?}",
            warm.outcome,
        );
        let coords_f2 = mode_coords_from_outcome(&warm.outcome);
        // The ODE was re-integrated against f2 (magnitude 20 vs 10): at least one
        // coordinate must differ.
        assert!(
            coords_f1
                .iter()
                .zip(coords_f2.iter())
                .any(|(v1, v2)| { v1.iter().zip(v2.iter()).any(|(a, b)| (a - b).abs() > 1e-15) }),
            "forcing-only re-integration must change the mode_coords",
        );

        // The warm-hit result must equal a fresh cold run with f2 (prior=None).
        // This pins that the cached setup (grid + prepared integrators) produces
        // the correct reference answer, not just a result that happens to differ
        // from the f1 cold run.
        let cold_f2 = run_transient_response(
            &transient_inputs(modal.clone(), f2.clone(), t_start, t_end, dt),
            None,
            &handle,
        );
        let coords_f2_cold = mode_coords_from_outcome(&cold_f2.outcome);
        assert_eq!(
            coords_f2.len(),
            coords_f2_cold.len(),
            "warm-hit and cold-f2 must produce the same number of modes",
        );
        for (i, (warm_mode, cold_mode)) in coords_f2.iter().zip(coords_f2_cold.iter()).enumerate() {
            assert_eq!(
                warm_mode.len(),
                cold_mode.len(),
                "mode {i}: warm-hit and cold-f2 must produce the same number of time steps",
            );
            for (j, (w, c)) in warm_mode.iter().zip(cold_mode.iter()).enumerate() {
                assert!(
                    (w - c).abs() < 1e-12,
                    "mode {i} step {j}: warm-hit coord {w:.6e} differs from cold-f2 ref \
                     {c:.6e} by {:.6e} (must be < 1e-12 — cached setup must reproduce \
                     the from-scratch result)",
                    (w - c).abs(),
                );
            }
        }

        // ── discrimination: cache MISS for changed inputs ──

        // (a) different frequency_hz → MISS
        let mode0_alt = mode_struct(45.0, 0.01, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0]);
        let mode1_alt = mode_struct(250.0, 0.02, &[0.0, 0.0, 0.0, 0.0, 0.0, -0.7, 0.0, 0.0, 0.4]);
        let modal_alt_freq = modal_result_with_modes(vec![mode0_alt, mode1_alt]);
        let prior2 = cache1.clone().into_opaque_state().0;
        let miss_freq = run_transient_response(
            &transient_inputs(modal_alt_freq, f1.clone(), t_start, t_end, dt),
            Some(&prior2),
            &handle,
        );
        assert!(
            !miss_freq.reused_setup,
            "changed frequency_hz must be a cache MISS"
        );

        // (b) different dt → MISS
        let prior3 = cache1.clone().into_opaque_state().0;
        let miss_dt = run_transient_response(
            &transient_inputs(modal.clone(), f1.clone(), t_start, t_end, 0.010),
            Some(&prior3),
            &handle,
        );
        assert!(!miss_dt.reused_setup, "changed dt must be a cache MISS");

        // (c) different t_end → MISS
        let prior4 = cache1.clone().into_opaque_state().0;
        let miss_tend = run_transient_response(
            &transient_inputs(modal.clone(), f1.clone(), t_start, 0.2, dt),
            Some(&prior4),
            &handle,
        );
        assert!(
            !miss_tend.reused_setup,
            "changed t_end must be a cache MISS"
        );
    }

    // ── task λ step-7: cancellation tests (RED → GREEN in step-8) ────────────

    /// step-7λ (RED → GREEN in step-8): cooperative cancellation in
    /// `run_transient_response`.
    ///
    /// (a) A pre-cancelled `CancellationHandle` with valid 2-mode ModalResult
    ///     + non-empty forcing + valid grid yields `ComputeOutcome::Cancelled`
    ///     and `reused_setup == false` (a cancelled run reuses nothing).
    /// (b) Regression: a fresh handle still yields `ComputeOutcome::Completed`
    ///     (the added polls leave the happy path intact).
    ///
    /// RED: step-6's core ignores the handle at entry, so a pre-cancelled run
    /// still Completes (assertion (a) fails).
    #[test]
    fn run_transient_response_honors_cancellation() {
        let mode0 = mode_struct(40.0, 0.01, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0]);
        let mode1 = mode_struct(250.0, 0.02, &[0.0, 0.0, 0.0, 0.0, 0.0, -0.7, 0.0, 0.0, 0.4]);
        let modal = modal_result_with_modes(vec![mode0, mode1]);
        let forcing = forcing_history(vec![step_force("tip", [0.0, 0.0, 1.0], 10.0, 0.0)]);
        let (t_start, t_end, dt) = (0.0_f64, 0.1_f64, 0.005_f64);
        let inputs = transient_inputs(modal, forcing, t_start, t_end, dt);

        // (a) pre-cancelled → Cancelled, reused_setup = false
        let cancelled = CancellationHandle::new();
        cancelled.cancel();
        let run = run_transient_response(&inputs, None, &cancelled);
        assert!(
            matches!(run.outcome, ComputeOutcome::Cancelled),
            "a pre-cancelled handle must yield ComputeOutcome::Cancelled; got {:?}",
            run.outcome,
        );
        assert!(
            !run.reused_setup,
            "a cancelled run must report reused_setup = false"
        );

        // (b) fresh handle → Completed (happy path unaffected by the added polls)
        let fresh = CancellationHandle::new();
        let ok = run_transient_response(&inputs, None, &fresh);
        assert!(
            matches!(ok.outcome, ComputeOutcome::Completed { .. }),
            "a fresh handle must Complete; got {:?}",
            ok.outcome,
        );
    }

    // ── task-4470: cross-path density convergence ────────────────────────────

    /// Helper: build a body `Value::StructureInstance` whose `material` field
    /// is the given material value (for feeding to `resolve_body_density`).
    fn body_with_material(material: Value) -> Value {
        struct_instance("Body", vec![("material".to_string(), material)])
    }

    /// task-4470 step-3 (RED → GREEN in step-4): assert that a single
    /// `ElasticMaterial` Value with a **positive** dimensioned-Scalar `density`
    /// yields **identical** density values from both the modal and dynamics
    /// resolution paths, and that the two paths diverge by design at the
    /// missing-density tail (modal strict → E_ModalNoMassMatrix; dynamics →
    /// None + E_DynamicsNoDensity Error — ambient-default-material C task 4498
    /// replaced the former water default with E_DynamicsNoDensity, task 4498).
    ///
    /// **Scope of the convergence invariant:** identical ρ holds only on the
    /// *positive* material rung.  A non-positive (≤ 0) or NaN material density
    /// intentionally diverges earlier, on the *material* rung itself: modal's
    /// local positivity guard (`*si_value > 0.0`) short-circuits to
    /// `Err(E_ModalNoMassMatrix)`, while dynamics returns the raw value verbatim
    /// for the downstream PSD hook to validate.  This positivity filtering is
    /// deliberately **not** part of the shared `resolve_density_strict` rung-walk
    /// (mass_props.rs is Value-free and does not validate magnitude — see
    /// design decision "Keep modal's positivity validation in the eval layer").
    ///
    /// The explicit-rung agreement (when a caller-supplied explicit density
    /// overrides the material rung) is verified separately by
    /// `strict_shared_rung_walk_invariant` in
    /// `crates/reify-stdlib/src/dynamics/mass_props.rs`, which covers the case
    /// modal intentionally never exercises (modal passes `explicit = None`).
    ///
    /// RED: `crate::dynamics_ops::resolve_body_density` is private until
    /// step-4 bumps it to `pub(crate)` → compile error.
    #[test]
    fn cross_path_density_convergence_modal_equals_dynamics() {
        // ── shared positive-density material ────────────────────────────────
        let material = material_with_density(Some(7850.0));

        // (1) Modal path: extract_density_or_degenerate reads the density
        //     directly from the material Value.
        let modal_rho = match extract_density_or_degenerate(&material) {
            Ok(rho) => rho,
            Err(_) => panic!("positive density must pass the modal guard"),
        };

        // (2) Dynamics path: resolve_body_density reads body.material.density
        //     via body_material_density / cell_f64.
        let body = body_with_material(material.clone());
        let mut diags: Vec<Diagnostic> = Vec::new();
        let dyn_rho = crate::dynamics_ops::resolve_body_density(&body, None, &mut diags)
            .expect("body with positive material density must resolve");

        // (3) Both paths must return the same value.
        assert!(
            (modal_rho - 7850.0).abs() < 1e-9,
            "modal path must return 7850.0; got {modal_rho}",
        );
        assert!(
            (dyn_rho - 7850.0).abs() < 1e-9,
            "dynamics path must return 7850.0; got {dyn_rho}",
        );
        assert!(
            (modal_rho - dyn_rho).abs() < 1e-9,
            "modal and dynamics paths must agree; modal={modal_rho} dyn={dyn_rho}",
        );
        // Both agree with the shared rung-walk.
        let strict_rho = resolve_density_strict(None, Some(7850.0))
            .map(|(d, _)| d)
            .expect("material rung must return Some");
        assert!(
            (modal_rho - strict_rho).abs() < 1e-9,
            "modal rho must equal resolve_density_strict result; modal={modal_rho} strict={strict_rho}",
        );
        assert!(
            (dyn_rho - strict_rho).abs() < 1e-9,
            "dynamics rho must equal resolve_density_strict result; dyn={dyn_rho} strict={strict_rho}",
        );
        // No diagnostic emitted on the positive-density path.
        assert!(
            diags.is_empty(),
            "no diagnostics expected on the positive-density dynamics path; got {diags:?}",
        );

        // ── tail divergence by design ────────────────────────────────────────

        // (4) Modal STRICT tail: missing density → E_ModalNoMassMatrix, never water.
        let missing_material = material_with_density(None);
        match extract_density_or_degenerate(&missing_material) {
            Err(outcome) => assert_no_mass_degenerate(outcome),
            Ok(d) => panic!("missing density must short-circuit; got Ok({d})"),
        }

        // (5) Dynamics no-density tail: bare body with no material density →
        //     None + E_DynamicsNoDensity Error (water default removed in task 4498).
        let bare_body = struct_instance("Body", vec![]);
        let mut water_diags: Vec<Diagnostic> = Vec::new();
        let no_density_result =
            crate::dynamics_ops::resolve_body_density(&bare_body, None, &mut water_diags);
        assert!(
            no_density_result.is_none(),
            "bare body with no material density must return None (E_DynamicsNoDensity); \
             got {no_density_result:?}",
        );
        let has_no_density_error = water_diags.iter().any(|d| {
            d.code == Some(reify_core::DiagnosticCode::DynamicsNoDensity)
                && d.severity == reify_core::Severity::Error
        });
        assert!(
            has_no_density_error,
            "dynamics no-density tail must emit E_DynamicsNoDensity Error (task 4498); \
             got {water_diags:?}",
        );
    }

    // ── Part-field echo migration (step-5 RED / step-6 GREEN) ────────────────

    #[test]
    fn echo_part_field_is_part_instance() {
        // placeholder_part() must return a zero-field opaque Part StructureInstance.
        // The two non-degenerate runtime paths (run_modal_analysis, run_transient_response)
        // call placeholder_part() directly, so a regression there would also break
        // this assertion via the shared helper — no separate integration test needed.
        let part_val = placeholder_part();
        match &part_val {
            Value::StructureInstance(si) => {
                assert_eq!(
                    si.type_name, "Part",
                    "placeholder_part type_name must be Part"
                );
                assert!(
                    si.fields.is_empty(),
                    "placeholder_part must be zero-field; got {:?}",
                    si.fields
                );
            }
            other => panic!("placeholder_part() must be StructureInstance; got {other:?}"),
        }

        // degenerate_modal_result().fields["part"] must be a Part StructureInstance.
        let modal_result = degenerate_modal_result();
        match &modal_result {
            Value::StructureInstance(si) => {
                let part = si
                    .fields
                    .get("part")
                    .expect("degenerate_modal_result must have a 'part' field");
                match part {
                    Value::StructureInstance(p) => {
                        assert_eq!(p.type_name, "Part");
                        assert!(p.fields.is_empty());
                    }
                    other => {
                        panic!(
                            "degenerate_modal_result.part must be Part StructureInstance; got {other:?}"
                        )
                    }
                }
            }
            other => panic!("degenerate_modal_result() must be StructureInstance; got {other:?}"),
        }

        // degenerate_displacement_history().fields["part"] must also be Part.
        let dth = degenerate_displacement_history();
        match &dth {
            Value::StructureInstance(si) => {
                let part = si
                    .fields
                    .get("part")
                    .expect("degenerate_displacement_history must have a 'part' field");
                match part {
                    Value::StructureInstance(p) => {
                        assert_eq!(p.type_name, "Part");
                        assert!(p.fields.is_empty());
                    }
                    other => {
                        panic!(
                            "degenerate_displacement_history.part must be Part StructureInstance; got {other:?}"
                        )
                    }
                }
            }
            other => {
                panic!("degenerate_displacement_history() must be StructureInstance; got {other:?}")
            }
        }
    }

    // ── Mechanism-modal M/K assembly tests (task 4271 steps 3–4) ────────────

    /// Read entry `(r, c)` from a `SparseRowMat`; returns `0.0` if absent.
    /// Mirrors the helper in `reify_solver_elastic::joint_stiffness` tests.
    fn get_entry(mat: &SparseRowMat<usize, f64>, r: usize, c: usize) -> f64 {
        let sym = mat.symbolic();
        let cols = sym.col_idx_of_row_raw(r);
        let vals = mat.val_of_row(r);
        for (col_raw, &val) in cols.iter().zip(vals.iter()) {
            if *col_raw == c {
                return val;
            }
        }
        0.0
    }

    /// Build a minimal `MassProperties` StructureInstance for test fixtures.
    /// `mass` is in kg (SI).
    fn mass_props_solid(mass: f64) -> Value {
        let zero3 = Value::List(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(0.0)]);
        let zero_row = vec![Value::Real(0.0), Value::Real(0.0), Value::Real(0.0)];
        let fields: PersistentMap<String, Value> = [
            (
                "mass".to_string(),
                Value::Scalar {
                    si_value: mass,
                    dimension: DimensionVector::MASS,
                },
            ),
            ("com".to_string(), zero3),
            (
                "inertia".to_string(),
                Value::Matrix(vec![
                    zero_row.clone(),
                    zero_row.clone(),
                    zero_row.clone(),
                ]),
            ),
        ]
        .into_iter()
        .collect();
        Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: "MassProperties".to_string(),
            version: 1,
            fields,
        }))
    }

    /// Build a minimal translational flexure joint `Value::Map` with a
    /// `spring_rate` in `TRANSLATIONAL_STIFFNESS` (N/m).
    ///
    /// Mirrors a prismatic flexure — the correct DOF model is `λ = k / m_body`.
    fn flexure_joint(spring_rate: f64) -> Value {
        use std::collections::BTreeMap;
        let mut m = BTreeMap::new();
        m.insert(
            Value::String("kind".to_string()),
            Value::String("prismatic_flexure".to_string()),
        );
        m.insert(
            Value::String("spring_rate".to_string()),
            Value::Scalar {
                si_value: spring_rate,
                dimension: DimensionVector::TRANSLATIONAL_STIFFNESS,
            },
        );
        Value::Map(m)
    }

    /// Build a minimal rotational flexure joint `Value::Map` with a
    /// `spring_rate` in `ROTATIONAL_STIFFNESS` (N·m/rad²).
    ///
    /// Mirrors a notch/revolute flexure — `assemble_mechanism_km` should warn
    /// and skip this contribution (treating the joint as rigid) because the
    /// correct DOF model is `λ = k_θ / I_body`, not `k_θ / m_body`.
    fn rotational_flexure_joint(spring_rate: f64) -> Value {
        use std::collections::BTreeMap;
        let mut m = BTreeMap::new();
        m.insert(
            Value::String("kind".to_string()),
            Value::String("notch_revolute".to_string()),
        );
        m.insert(
            Value::String("spring_rate".to_string()),
            Value::Scalar {
                si_value: spring_rate,
                dimension: DimensionVector::ROTATIONAL_STIFFNESS,
            },
        );
        Value::Map(m)
    }

    /// Build a minimal rigid joint `Value::Map` (no `spring_rate` key).
    fn rigid_joint() -> Value {
        use std::collections::BTreeMap;
        let mut m = BTreeMap::new();
        m.insert(
            Value::String("kind".to_string()),
            Value::String("revolute".to_string()),
        );
        Value::Map(m)
    }

    /// Build a one-body mechanism `Value::Map` with the given solid and joint.
    fn one_body_mechanism(solid: Value, joint: Value) -> Value {
        use std::collections::BTreeMap;
        // body record: { "id": 0, "solid": solid, "at": joint, "parent": Undef, "pose": Undef }
        let mut body = BTreeMap::new();
        body.insert(Value::String("id".to_string()), Value::Int(0));
        body.insert(Value::String("solid".to_string()), solid);
        body.insert(Value::String("at".to_string()), joint);
        body.insert(Value::String("parent".to_string()), Value::Undef);
        body.insert(Value::String("pose".to_string()), Value::Undef);
        let body_val = Value::Map(body);
        // mechanism: { "kind": "mechanism", "bodies": [body], "joint_parents": {}, "loop_closures": [], "next_id": 1 }
        let mut mech = BTreeMap::new();
        mech.insert(
            Value::String("kind".to_string()),
            Value::String("mechanism".to_string()),
        );
        mech.insert(
            Value::String("bodies".to_string()),
            Value::List(vec![body_val]),
        );
        mech.insert(
            Value::String("joint_parents".to_string()),
            Value::Map(BTreeMap::new()),
        );
        mech.insert(
            Value::String("loop_closures".to_string()),
            Value::List(vec![]),
        );
        mech.insert(Value::String("next_id".to_string()), Value::Int(1));
        Value::Map(mech)
    }

    /// Step-3 RED / Step-4 GREEN: `assemble_mechanism_km` returns the correct
    /// diagonal K and M for a one-body mechanism.
    ///
    /// Case A: flexure joint with spring_rate k → n_dof=1, M[0,0]=m, K[0,0]=k.
    /// Case B: rigid joint (no spring_rate) → n_dof=1, M[0,0]=m, K[0,0]=0.
    ///
    /// RED until step-4 adds `assemble_mechanism_km`.
    #[test]
    fn assemble_mechanism_km_returns_diagonal_k_and_m() {
        let m_val = 0.5_f64;
        let k_val = 1234.5_f64;

        // Case A: flexure joint (TRANSLATIONAL_STIFFNESS) → K[0,0] = k, M[0,0] = m,
        // no warnings.
        {
            let mech = one_body_mechanism(mass_props_solid(m_val), flexure_joint(k_val));
            let (km_opt, warnings) = assemble_mechanism_km(&mech);
            let (k, m, n_dof) =
                km_opt.expect("one-body flexure mechanism must yield Some(K,M,n_dof)");
            assert_eq!(n_dof, 1, "one tree body → n_dof=1");
            assert_eq!(m.nrows(), 1, "M must be 1×1");
            assert_eq!(k.nrows(), 1, "K must be 1×1");
            assert!(warnings.is_empty(), "TRANSLATIONAL_STIFFNESS spring should produce no warnings");
            let m00 = get_entry(&m, 0, 0);
            let k00 = get_entry(&k, 0, 0);
            assert!(
                (m00 - m_val).abs() < 1e-12,
                "M[0,0] = {m00} should equal body mass {m_val}"
            );
            assert!(
                (k00 - k_val).abs() < 1e-12,
                "K[0,0] = {k00} should equal spring_rate {k_val}"
            );
        }

        // Case B: rigid joint → K[0,0] = 0, M[0,0] = m, no warnings.
        {
            let mech = one_body_mechanism(mass_props_solid(m_val), rigid_joint());
            let (km_opt, warnings) = assemble_mechanism_km(&mech);
            let (k, m, n_dof) =
                km_opt.expect("one-body rigid mechanism must yield Some(K,M,n_dof)");
            assert_eq!(n_dof, 1, "one tree body → n_dof=1");
            assert!(warnings.is_empty(), "rigid joint should produce no warnings");
            let m00 = get_entry(&m, 0, 0);
            let k00 = get_entry(&k, 0, 0);
            assert!(
                (m00 - m_val).abs() < 1e-12,
                "M[0,0] = {m00} should equal body mass {m_val}"
            );
            assert!(
                k00.abs() < 1e-15,
                "K[0,0] = {k00} must be 0 for a rigid joint (no spring_rate)"
            );
        }

        // Case C: rotational stiffness joint → K[0,0] = 0 (skipped), M[0,0] = m,
        // one W_MechanismModalRotationalDOF warning.
        {
            let mech =
                one_body_mechanism(mass_props_solid(m_val), rotational_flexure_joint(k_val));
            let (km_opt, warnings) = assemble_mechanism_km(&mech);
            let (k, m, n_dof) =
                km_opt.expect("one-body rotational-flexure mechanism must yield Some(...)");
            assert_eq!(n_dof, 1, "one tree body → n_dof=1");
            assert_eq!(
                warnings.len(),
                1,
                "ROTATIONAL_STIFFNESS spring should produce exactly one warning"
            );
            assert!(
                warnings[0].message.contains("W_MechanismModalRotationalDOF"),
                "warning should be W_MechanismModalRotationalDOF, got: {}",
                warnings[0].message
            );
            let m00 = get_entry(&m, 0, 0);
            let k00 = get_entry(&k, 0, 0);
            assert!(
                (m00 - m_val).abs() < 1e-12,
                "M[0,0] = {m00} should equal body mass {m_val}"
            );
            assert!(
                k00.abs() < 1e-15,
                "rotational spring must be skipped → K[0,0] = 0 (treated as rigid)"
            );
        }
    }

    /// Amendment S2: `assemble_mechanism_km` emits a `W_MechanismModalUnexpectedSpringDim`
    /// warning (and treats the spring as rigid) when a body's `spring_rate` has a
    /// dimension that is neither `TRANSLATIONAL_STIFFNESS` nor `DIMENSIONLESS`.
    ///
    /// Pins the stricter dimension gate in `spring_rate_for_lumped_dof`: only
    /// TRANSLATIONAL_STIFFNESS (N/m) and DIMENSIONLESS are accepted; all other
    /// finite-scalar dimensions (FORCE, LENGTH, PRESSURE, etc.) must warn-and-skip.
    #[test]
    fn assemble_mechanism_km_warns_on_unexpected_spring_dim() {
        use std::collections::BTreeMap;

        let m_val = 1.0_f64;
        let k_wrong = 500.0_f64; // some non-zero value

        // Build a joint whose spring_rate has a FORCE dimension (N) — neither
        // translational stiffness (N/m) nor dimensionless.
        let wrong_dim_joint = {
            let mut m = BTreeMap::new();
            m.insert(
                Value::String("kind".to_string()),
                Value::String("prismatic_flexure".to_string()),
            );
            m.insert(
                Value::String("spring_rate".to_string()),
                Value::Scalar {
                    si_value: k_wrong,
                    dimension: DimensionVector::FORCE, // intentionally wrong
                },
            );
            Value::Map(m)
        };

        let mech = one_body_mechanism(mass_props_solid(m_val), wrong_dim_joint);
        let (km_opt, warnings) = assemble_mechanism_km(&mech);

        // Must still succeed (spring treated as rigid, not a fatal failure).
        let (k, m, n_dof) = km_opt.expect(
            "unexpected-dim spring must still yield Some(K,M,n_dof) with the spring treated as rigid"
        );
        assert_eq!(n_dof, 1);
        let m00 = get_entry(&m, 0, 0);
        let k00 = get_entry(&k, 0, 0);
        assert!(
            (m00 - m_val).abs() < 1e-12,
            "M[0,0]={m00} should equal body mass {m_val}"
        );
        assert!(
            k00.abs() < 1e-15,
            "unexpected-dim spring must be treated as rigid → K[0,0]={k00} should be 0"
        );

        // Must emit exactly one W_MechanismModalUnexpectedSpringDim warning.
        assert_eq!(
            warnings.len(),
            1,
            "unexpected-dim spring should produce exactly one warning; got {warnings:?}"
        );
        assert!(
            warnings[0].message.contains("W_MechanismModalUnexpectedSpringDim"),
            "warning should be W_MechanismModalUnexpectedSpringDim, got: {}",
            warnings[0].message
        );
    }

    /// Amendment S5: `solve_mechanism_modal_trampoline` includes the offending
    /// body's list-index and `id` field in the `E_MechanismModalNoMass` diagnostic
    /// when a body has a MassProperties solid but no resolvable mass (i.e. the
    /// `mass` field is absent or of the wrong type).
    ///
    /// Pins that `assemble_mechanism_km` now returns a per-body diagnostic rather
    /// than an opaque `None`.
    #[test]
    fn mechanism_modal_no_mass_diagnostic_includes_body_index() {
        use std::collections::BTreeMap;

        // Build a one-body mechanism where the body has NO solid at all (not even
        // a MassProperties stub) — resolve_body_mass returns None for this body.
        // The body has id=42 so we can verify the id appears in the diagnostic.
        let mut body = BTreeMap::new();
        body.insert(Value::String("id".to_string()), Value::Int(42));
        // No "solid" key → resolve_body_mass returns None
        body.insert(Value::String("at".to_string()), rigid_joint());
        body.insert(Value::String("parent".to_string()), Value::Undef);

        let mut mech = BTreeMap::new();
        mech.insert(Value::String("kind".to_string()), Value::String("mechanism".to_string()));
        mech.insert(Value::String("bodies".to_string()), Value::List(vec![Value::Map(body)]));
        mech.insert(
            Value::String("joint_parents".to_string()),
            Value::Map(BTreeMap::new()),
        );
        mech.insert(Value::String("loop_closures".to_string()), Value::List(vec![]));
        mech.insert(Value::String("next_id".to_string()), Value::Int(43));
        let mech_val = Value::Map(mech);

        let options = struct_instance("ModalOptions", vec![]);
        let value_inputs = vec![mech_val, options];
        let outcome = solve_mechanism_modal_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );

        let ComputeOutcome::Completed { diagnostics, .. } = outcome else {
            panic!("expected Completed outcome");
        };

        // Must emit at least one Error diagnostic.
        let error_diags: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.severity == reify_core::Severity::Error)
            .collect();
        assert!(
            !error_diags.is_empty(),
            "must emit ≥1 Error diagnostic; got {diagnostics:?}",
        );

        // The error message must contain the body list index (0) and the id (42).
        let combined: String = error_diags.iter().map(|d| d.message.as_str()).collect::<Vec<_>>().join(" ");
        assert!(
            combined.contains("index 0"),
            "error message must include body list index 0; got: {combined}",
        );
        assert!(
            combined.contains("id=42"),
            "error message must include body id=42; got: {combined}",
        );
    }

    /// Degenerate path: `solve_mechanism_modal_trampoline` returns a Completed
    /// outcome with an empty modes list and at least one Error-severity diagnostic
    /// when the mechanism has no spanning-tree bodies.
    ///
    /// This pins the `E_MechanismModalNoMass` error path added in step-6 so that
    /// a regression that, e.g., stops emitting the Error diagnostic or returns a
    /// non-empty modes list on an empty-body mechanism is caught immediately.
    #[test]
    fn mechanism_modal_degenerate_empty_bodies_returns_error_diagnostic() {
        use std::collections::BTreeMap;

        // Mechanism with an empty bodies list → assemble_mechanism_km returns None.
        let mut mech = BTreeMap::new();
        mech.insert(
            Value::String("kind".to_string()),
            Value::String("mechanism".to_string()),
        );
        mech.insert(
            Value::String("bodies".to_string()),
            Value::List(vec![]),
        );
        mech.insert(
            Value::String("joint_parents".to_string()),
            Value::Map(BTreeMap::new()),
        );
        mech.insert(
            Value::String("loop_closures".to_string()),
            Value::List(vec![]),
        );
        mech.insert(Value::String("next_id".to_string()), Value::Int(0));
        let mech_val = Value::Map(mech);

        let options = struct_instance("ModalOptions", vec![]);
        let value_inputs = vec![mech_val, options];
        let outcome = solve_mechanism_modal_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );

        let ComputeOutcome::Completed { result, diagnostics, .. } = outcome else {
            panic!("degenerate path must return Completed; got non-Completed outcome");
        };

        // Must emit at least one Error diagnostic.
        assert!(
            diagnostics.iter().any(|d| d.severity == reify_core::Severity::Error),
            "degenerate path must emit ≥1 Error diagnostic; got {diagnostics:?}",
        );

        // Result must be a ModalResult StructureInstance with an empty modes list.
        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!(
                "degenerate result must be a ModalResult StructureInstance; got {other:?}"
            ),
        };
        assert_eq!(
            data.type_name, "ModalResult",
            "degenerate result type_name must be ModalResult; got {:?}",
            data.type_name
        );
        let modes = match data.fields.get("modes") {
            Some(Value::List(m)) => m,
            other => panic!("modes field must be a List; got {other:?}"),
        };
        assert!(
            modes.is_empty(),
            "degenerate path must return an empty modes list; got {modes:?}",
        );
    }

    /// Degenerate path: `solve_mechanism_modal_trampoline` returns a Completed
    /// outcome with an empty modes list and a distinct `E_MechanismModalClosedChain`
    /// Error diagnostic when the mechanism has non-empty `loop_closures`.
    ///
    /// Pins the amendment from the code review (suggestion 2): the closed-chain
    /// error must be distinguishable from the "no spanning-tree bodies / no mass"
    /// error so users understand why their mechanism was rejected.
    #[test]
    fn mechanism_modal_closed_chain_returns_distinct_error_diagnostic() {
        use std::collections::BTreeMap;

        // A mechanism with one loop_closure — the topology is closed-chain.
        // Content of the closure record doesn't matter; the pre-check only looks
        // at whether the list is non-empty.
        let dummy_closure = Value::Map(BTreeMap::new());
        let mut mech = BTreeMap::new();
        mech.insert(Value::String("kind".to_string()), Value::String("mechanism".to_string()));
        mech.insert(Value::String("bodies".to_string()), Value::List(vec![]));
        mech.insert(
            Value::String("joint_parents".to_string()),
            Value::Map(BTreeMap::new()),
        );
        mech.insert(
            Value::String("loop_closures".to_string()),
            Value::List(vec![dummy_closure]),
        );
        mech.insert(Value::String("next_id".to_string()), Value::Int(0));
        let mech_val = Value::Map(mech);

        let options = struct_instance("ModalOptions", vec![]);
        let value_inputs = vec![mech_val, options];
        let outcome = solve_mechanism_modal_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );

        let ComputeOutcome::Completed { result, diagnostics, .. } = outcome else {
            panic!("closed-chain path must return Completed; got non-Completed outcome");
        };

        // Must emit exactly the closed-chain error, not the no-mass error.
        assert!(
            diagnostics.iter().any(|d| {
                d.severity == reify_core::Severity::Error
                    && d.message.contains("E_MechanismModalClosedChain")
            }),
            "closed-chain must emit E_MechanismModalClosedChain Error diagnostic; \
             got {diagnostics:?}",
        );
        assert!(
            !diagnostics.iter().any(|d| d.message.contains("E_MechanismModalNoMass")),
            "closed-chain must NOT emit E_MechanismModalNoMass (wrong attribution); \
             got {diagnostics:?}",
        );

        // Result must still be a degenerate ModalResult with an empty modes list.
        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!(
                "closed-chain degenerate result must be ModalResult StructureInstance; \
                 got {other:?}"
            ),
        };
        assert_eq!(data.type_name, "ModalResult");
        let modes = match data.fields.get("modes") {
            Some(Value::List(m)) => m,
            other => panic!("modes field must be a List; got {other:?}"),
        };
        assert!(modes.is_empty(), "degenerate result must have empty modes; got {modes:?}");
    }

    // ── Mechanism-modal first-mode frequency tests (task 4271 steps 5–6) ────

    /// Build a two-body mechanism `Value::Map` (no loop_closures) with the
    /// given solids and inbound joints for body 0 and body 1.
    fn two_body_mechanism(solid0: Value, joint0: Value, solid1: Value, joint1: Value) -> Value {
        use std::collections::BTreeMap;
        let mut body0 = BTreeMap::new();
        body0.insert(Value::String("id".to_string()), Value::Int(0));
        body0.insert(Value::String("solid".to_string()), solid0);
        body0.insert(Value::String("at".to_string()), joint0);
        body0.insert(Value::String("parent".to_string()), Value::Undef);
        body0.insert(Value::String("pose".to_string()), Value::Undef);
        let mut body1 = BTreeMap::new();
        body1.insert(Value::String("id".to_string()), Value::Int(1));
        body1.insert(Value::String("solid".to_string()), solid1);
        body1.insert(Value::String("at".to_string()), joint1);
        body1.insert(Value::String("parent".to_string()), Value::Int(0));
        body1.insert(Value::String("pose".to_string()), Value::Undef);
        let mut mech = BTreeMap::new();
        mech.insert(
            Value::String("kind".to_string()),
            Value::String("mechanism".to_string()),
        );
        mech.insert(
            Value::String("bodies".to_string()),
            Value::List(vec![Value::Map(body0), Value::Map(body1)]),
        );
        mech.insert(
            Value::String("joint_parents".to_string()),
            Value::Map(BTreeMap::new()),
        );
        mech.insert(
            Value::String("loop_closures".to_string()),
            Value::List(vec![]),
        );
        mech.insert(Value::String("next_id".to_string()), Value::Int(2));
        Value::Map(mech)
    }

    /// Step-5 RED / Step-6 GREEN: `solve_mechanism_modal_trampoline` returns
    /// the correct first-mode frequency for a flexure-jointed mechanism.
    ///
    /// Mirrors `joint_stiffness_modal_frequency.rs` (the κ-kernel test):
    /// for a diagonal lumped spring-mass system λ₀ = k/m is closed-form exact,
    /// so the recovered f = √(k/m)/(2π) should agree to ≪ 2% tolerance.
    ///
    /// Case A (n_dof=1 → anchor-pad path): single body, mass m=0.5 kg,
    ///   spring_rate k = 2.65·E·I/L (Howell cantilever values from the kernel test).
    ///   Asserts modes[0].frequency ≈ √(k/m)/(2π) within 2%.
    ///
    /// Case B (n_dof=2 → direct solve, no pad): two bodies with distinct
    ///   spring rates k0,k1 and masses m0,m1 such that √(k0/m0) < √(k1/m1).
    ///   Asserts modes[0].frequency ≈ √(k0/m0)/(2π) (lowest mode, ascending).
    ///
    /// RED until step-6 implements run_mechanism_modal / solve_mechanism_modal_trampoline.
    #[test]
    fn mechanism_modal_first_mode_frequency() {
        use std::f64::consts::PI;
        let options = struct_instance("ModalOptions", vec![]);

        // ── Case A: single body, n_dof=1 → anchor-pad path ──────────────────
        {
            // Howell cantilever geometry from the kernel test (§10.1)
            let e = 200e9_f64;
            let l = 0.020_f64;
            let b = 0.005_f64;
            let h = 0.0005_f64;
            let i_sect = b * h.powi(3) / 12.0;
            let k = 2.65 * e * i_sect / l;
            let m = 0.5_f64;
            let expected_f = (k / m).sqrt() / (2.0 * PI);

            let mech = one_body_mechanism(mass_props_solid(m), flexure_joint(k));
            let value_inputs = vec![mech, options.clone()];
            let outcome = solve_mechanism_modal_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed { result, diagnostics, .. } = outcome else {
                panic!("Case A: expected Completed outcome");
            };
            assert!(
                !diagnostics.iter().any(|d| d.severity == reify_core::Severity::Error),
                "Case A: must not produce Error diagnostics; got {diagnostics:?}",
            );
            let data = match &result {
                Value::StructureInstance(d) => d,
                other => panic!("Case A: expected ModalResult StructureInstance, got {other:?}"),
            };
            assert_eq!(data.type_name, "ModalResult", "Case A: result must be ModalResult");
            let modes = match data.fields.get("modes") {
                Some(Value::List(m)) => m,
                other => panic!("Case A: modes must be a List; got {other:?}"),
            };
            assert!(!modes.is_empty(), "Case A: must return ≥ 1 mode");
            let mode0 = match &modes[0] {
                Value::StructureInstance(d) => d,
                other => panic!("Case A: modes[0] must be a Mode StructureInstance; got {other:?}"),
            };
            let f0 = match mode0.fields.get("frequency") {
                Some(Value::Scalar { si_value, .. }) => *si_value,
                other => panic!("Case A: modes[0].frequency must be a Scalar; got {other:?}"),
            };
            let rel_err = (f0 - expected_f).abs() / expected_f;
            assert!(
                rel_err <= 0.02,
                "Case A: first-mode frequency relative error {rel_err:.2e} > 2%: \
                 f0={f0:.6} Hz, expected={expected_f:.6} Hz (k={k:.4e} N/m, m={m} kg)",
            );
        }

        // ── Case B: two bodies, n_dof=2 → direct solve, no anchor pad ───────
        {
            // Body 0: lower frequency (smaller ω₀ = √(k0/m0))
            let k0 = 1_000.0_f64;
            let m0 = 2.0_f64;
            // Body 1: higher frequency (larger ω₁ = √(k1/m1))
            let k1 = 50_000.0_f64;
            let m1 = 0.1_f64;
            // Verify ordering: √(k0/m0) < √(k1/m1) ⟹ f0 < f1.
            assert!(
                (k0 / m0).sqrt() < (k1 / m1).sqrt(),
                "test precondition: body-0 frequency must be lower than body-1"
            );
            let expected_f0 = (k0 / m0).sqrt() / (2.0 * PI);

            let mech = two_body_mechanism(
                mass_props_solid(m0),
                flexure_joint(k0),
                mass_props_solid(m1),
                flexure_joint(k1),
            );
            let value_inputs = vec![mech, options.clone()];
            let outcome = solve_mechanism_modal_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed { result, .. } = outcome else {
                panic!("Case B: expected Completed outcome");
            };
            let data = match &result {
                Value::StructureInstance(d) => d,
                other => panic!("Case B: expected ModalResult StructureInstance, got {other:?}"),
            };
            let modes = match data.fields.get("modes") {
                Some(Value::List(m)) => m,
                other => panic!("Case B: modes must be a List; got {other:?}"),
            };
            assert!(modes.len() >= 2, "Case B: 2-DOF solve must return ≥ 2 modes");
            let mode0 = match &modes[0] {
                Value::StructureInstance(d) => d,
                other => panic!("Case B: modes[0] must be a Mode StructureInstance; got {other:?}"),
            };
            let f0 = match mode0.fields.get("frequency") {
                Some(Value::Scalar { si_value, .. }) => *si_value,
                other => panic!("Case B: modes[0].frequency must be a Scalar; got {other:?}"),
            };
            let rel_err = (f0 - expected_f0).abs() / expected_f0;
            assert!(
                rel_err <= 0.02,
                "Case B: first-mode frequency relative error {rel_err:.2e} > 2%: \
                 f0={f0:.6} Hz, expected={expected_f0:.6} Hz (k0={k0}, m0={m0})",
            );
        }
    }

    // ── step-7 test (RED until step-8) ───────────────────────────────────────

    /// RED: the ModalResult producer does not add a topology field yet.
    ///
    /// Drive run_modal_analysis with minimal valid modal inputs and assert
    /// that the resulting ModalResult StructureInstance always contains a
    /// `topology` field (the stable always-present contract for R3b).
    ///
    /// On the synthetic-beam path (today) the value is expected to be
    /// Value::Undef — the honest signal when no attributed mesh is available.
    #[test]
    fn modal_result_always_carries_topology_field() {
        let handle = CancellationHandle::new();
        let inputs = modal_inputs(0.02, 0.05, 0.1, STEEL_DENSITY, 2, None);
        let run = run_modal_analysis(&inputs, None, &handle);

        let ComputeOutcome::Completed { result, .. } = run.outcome else {
            panic!("expected Completed outcome");
        };
        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!("expected ModalResult StructureInstance, got {other:?}"),
        };
        assert!(
            data.fields.get("topology").is_some(),
            "ModalResult must always carry a `topology` field (stable R3b contract); \
             fields present: {:?}",
            data.fields.keys().collect::<Vec<_>>(),
        );
        // On the synthetic-beam path the value is Value::Undef (no attributed mesh).
        assert_eq!(
            data.fields.get("topology"),
            Some(&Value::Undef),
            "synthetic-beam modal path must emit Value::Undef topology (honest signal)"
        );
    }

    /// Amendment (amend: mechanism_modal topology contract) — Suggestion 1.
    ///
    /// Verify the mechanism_modal path ALSO always emits a `topology` field
    /// (the same always-present R3b contract as the beam-FEA path).
    /// Prior to the amendment, this path only had 6 fields with no `topology` key.
    #[test]
    fn mechanism_modal_result_always_carries_topology_field() {
        let options = struct_instance("ModalOptions", vec![]);
        let mech = one_body_mechanism(
            mass_props_solid(0.5),
            flexure_joint(1_000.0),
        );
        let value_inputs = vec![mech, options];
        let outcome = solve_mechanism_modal_trampoline(
            &value_inputs,
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let ComputeOutcome::Completed { result, .. } = outcome else {
            panic!("mechanism_modal: expected Completed outcome");
        };
        let data = match &result {
            Value::StructureInstance(d) => d,
            other => panic!(
                "mechanism_modal: expected ModalResult StructureInstance, got {other:?}"
            ),
        };
        assert_eq!(data.type_name, "ModalResult");
        assert!(
            data.fields.get("topology").is_some(),
            "mechanism_modal ModalResult must always carry a `topology` field \
             (stable R3b contract); fields present: {:?}",
            data.fields.keys().collect::<Vec<_>>(),
        );
        // Mechanism path has no B-rep attributed mesh → topology is Value::Undef.
        assert_eq!(
            data.fields.get("topology"),
            Some(&Value::Undef),
            "mechanism_modal path must emit Value::Undef topology (no attributed mesh)"
        );
    }

    /// Task #6875 step-3 (RED → GREEN in step-4): the mechanism-modal producer
    /// honors `ModalOptions.damping` per mode AND echoes the descriptor itself
    /// back on `ModalResult.damping`, exactly as the FEA path does.
    ///
    /// The echo is a distinct behaviour from the per-mode ζ landed in step-2:
    /// step-2 only touched `Mode.damping_ratio`, so this test is still RED on
    /// its `damping` assertions until step-4 replaces the hardcoded
    /// `("damping", Value::Undef)` in the step-(6) result_fields map.
    ///
    /// Case A pins that ζ is genuinely *per mode* (a two-body mechanism whose
    /// modes have different ω must get different ζ), so a single hoisted
    /// constant cannot pass. Cases B and C pin the two silent-undamped
    /// classifications, including the absent-descriptor path that keeps
    /// `printer_z_compliant_mount.ri` bit-identical.
    #[test]
    fn mechanism_modal_echoes_damping_descriptor_and_per_mode_zeta() {
        use std::f64::consts::PI;

        /// Drive the trampoline and unwrap to the `ModalResult` fields, asserting
        /// a Completed outcome with no Error diagnostics.
        fn run(mech: Value, options: Value) -> (Box<StructureInstanceData>, Vec<Diagnostic>) {
            let value_inputs = vec![mech, options];
            let outcome = solve_mechanism_modal_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed {
                result,
                diagnostics,
                ..
            } = outcome
            else {
                panic!("expected Completed outcome");
            };
            assert!(
                !diagnostics.iter().any(|d| d.severity == Severity::Error),
                "must not produce Error diagnostics; got {diagnostics:?}",
            );
            match result {
                Value::StructureInstance(d) => {
                    assert_eq!(d.type_name, "ModalResult");
                    (d, diagnostics)
                }
                other => panic!("expected ModalResult StructureInstance, got {other:?}"),
            }
        }

        /// Read the `modes` list off a ModalResult.
        fn modes_of(data: &StructureInstanceData) -> &Vec<Value> {
            match data.fields.get("modes") {
                Some(Value::List(m)) => m,
                other => panic!("modes must be a List; got {other:?}"),
            }
        }

        /// Read `(frequency_hz, damping_ratio)` off a `Mode`, asserting the
        /// frequency is a dimensioned `Scalar<Frequency>` and ζ is a `Real`.
        fn mode_f_and_zeta(mode: &Value, i: usize) -> (f64, f64) {
            let m = match mode {
                Value::StructureInstance(d) => d,
                other => panic!("modes[{i}] must be a Mode StructureInstance; got {other:?}"),
            };
            assert_eq!(m.type_name, "Mode");
            let f = match m.fields.get("frequency") {
                Some(Value::Scalar {
                    si_value,
                    dimension,
                }) if *dimension == DimensionVector::FREQUENCY => *si_value,
                other => panic!("mode {i} frequency must be Scalar<Frequency>; got {other:?}"),
            };
            let zeta = match m.fields.get("damping_ratio") {
                Some(Value::Real(z)) => *z,
                other => panic!("mode {i} damping_ratio must be Real; got {other:?}"),
            };
            (f, zeta)
        }

        // ── Case A: damped, two bodies (direct n_dof = 2 solve, no anchor pad) ─
        // k0/m0 = 500 and k1/m1 = 500_000 — two decades apart in ω, so a
        // per-mode ζ is unmistakably distinguishable from a hoisted constant.
        // (α, β) reuse the FEA-path fixture's shape: a nonzero α so the
        // stiffness-proportional and mass-proportional terms both contribute.
        {
            let alpha = 0.5_f64;
            let beta = 1e-4_f64;
            let mech = two_body_mechanism(
                mass_props_solid(2.0),
                flexure_joint(1_000.0),
                mass_props_solid(0.1),
                flexure_joint(50_000.0),
            );
            let options =
                modal_options(vec![("damping".to_string(), rayleigh_damping(alpha, beta))]);
            let (data, _diags) = run(mech, options);

            let modes = modes_of(&data);
            assert!(
                modes.len() >= 2,
                "Case A: 2-DOF solve must return ≥ 2 modes"
            );

            let mut zetas: Vec<f64> = Vec::new();
            for (i, mode) in modes.iter().enumerate() {
                let (f, zeta) = mode_f_and_zeta(mode, i);
                assert!(
                    f.is_finite() && f > 0.0,
                    "Case A: mode {i} frequency {f} must be finite > 0"
                );
                // The identity, recomputed from the SAME f64 the producer wrote
                // into Mode.frequency — both sides evaluate the same expression
                // on the same bits, so only fp associativity can separate them.
                // 1e-12 is the band the landed FEA-path assertion
                // (`trampoline_shapes_modal_result_with_rayleigh_damping`) uses;
                // no new threshold is introduced here.
                let omega = 2.0 * PI * f;
                let expected = rayleigh_damping_ratio(alpha, beta, omega);
                assert!(
                    expected > 0.0,
                    "Case A: fixture (α, β) must give nonzero ζ (≠ NoDamping)"
                );
                assert!(
                    (zeta - expected).abs() < 1e-12,
                    "Case A: mode {i} damping_ratio {zeta} != Rayleigh {expected} \
                     (α={alpha}, β={beta}, ω={omega})",
                );
                zetas.push(zeta);
            }

            // Per-mode, not a hoisted constant: the two modes have different ω
            // and therefore must have different ζ.
            assert!(
                (zetas[0] - zetas[1]).abs() > 0.0,
                "Case A: modes at different ω must have different ζ; a single \
                 hoisted constant would give {zetas:?}",
            );

            // ── THE STEP-3 RED ────────────────────────────────────────────────
            // ModalResult.damping must echo the caller's descriptor verbatim,
            // as `run_modal_analysis` does via `field_or`. RED while the
            // mechanism producer hardcodes Value::Undef.
            assert_eq!(
                data.fields.get("damping"),
                Some(&rayleigh_damping(alpha, beta)),
                "Case A: ModalResult.damping must echo the caller's \
                 RayleighDamping descriptor, not Value::Undef; got {:?}",
                data.fields.get("damping"),
            );
        }

        // ── Case B: explicit `NoDamping` — undamped, but still echoed ─────────
        {
            let no_damping = struct_instance("NoDamping", vec![]);
            let mech = one_body_mechanism(mass_props_solid(0.5), flexure_joint(1_000.0));
            let options = modal_options(vec![("damping".to_string(), no_damping.clone())]);
            let (data, _diags) = run(mech, options);

            let modes = modes_of(&data);
            assert!(!modes.is_empty(), "Case B: must return ≥ 1 mode");
            for (i, mode) in modes.iter().enumerate() {
                let (_f, zeta) = mode_f_and_zeta(mode, i);
                assert_eq!(
                    zeta, 0.0,
                    "Case B: NoDamping must give exactly ζ = 0 for mode {i}"
                );
            }
            assert_eq!(
                data.fields.get("damping"),
                Some(&no_damping),
                "Case B: ModalResult.damping must echo the NoDamping instance, \
                 not Value::Undef; got {:?}",
                data.fields.get("damping"),
            );
        }

        // ── Case C: absent descriptor — the `ModalOptions()` default ──────────
        // This is what `examples/flexures/printer_z_compliant_mount.ri` passes,
        // and it must stay bit-identical to the pre-#6875 output: ζ = 0 and a
        // `Value::Undef` damping echo (the `field_or` fallback).
        {
            let mech = one_body_mechanism(mass_props_solid(0.5), flexure_joint(1_000.0));
            let options = struct_instance("ModalOptions", vec![]);
            let (data, _diags) = run(mech, options);

            let modes = modes_of(&data);
            assert!(!modes.is_empty(), "Case C: must return ≥ 1 mode");
            for (i, mode) in modes.iter().enumerate() {
                let (_f, zeta) = mode_f_and_zeta(mode, i);
                assert_eq!(
                    zeta, 0.0,
                    "Case C: an absent damping descriptor must give exactly \
                     ζ = 0 for mode {i}"
                );
            }
            assert_eq!(
                data.fields.get("damping"),
                Some(&Value::Undef),
                "Case C: an absent damping descriptor must echo Value::Undef \
                 (the field_or fallback) — this is the bit-identical-output \
                 guarantee for printer_z_compliant_mount.ri"
            );
        }
    }

    /// Drive the mechanism-modal trampoline to a `Completed` outcome with no
    /// `Error` diagnostic and unwrap the `ModalResult` it built.
    fn solved_mechanism_modal_result(mech: Value, options: Value) -> Box<StructureInstanceData> {
        let outcome = solve_mechanism_modal_trampoline(
            &[mech, options],
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        );
        let ComputeOutcome::Completed {
            result,
            diagnostics,
            ..
        } = outcome
        else {
            panic!("expected Completed outcome");
        };
        assert!(
            !diagnostics.iter().any(|d| d.severity == Severity::Error),
            "must not produce Error diagnostics; got {diagnostics:?}",
        );
        match result {
            Value::StructureInstance(d) if d.type_name == "ModalResult" => d,
            other => panic!("expected a ModalResult StructureInstance, got {other:?}"),
        }
    }

    /// Task #7012: the fields the lumped generalized-coordinate model cannot
    /// define — `Mode.shape`, `Mode.participation_mass` and
    /// `ModalResult.boundary_conditions` — are honest `Value::Undef`, while
    /// the solved `frequency` / `damping_ratio` stay populated. The caller
    /// supplies a non-empty support list and a non-default
    /// `reference_direction`, the two inputs this path does not apply, so
    /// neither the old `[]` / `0.0` fakes nor an echo of the caller's list can
    /// pass.
    #[test]
    fn mechanism_modal_lumped_undefined_fields_are_honest_undef() {
        let mech = two_body_mechanism(
            mass_props_solid(2.0),
            flexure_joint(1_000.0),
            mass_props_solid(0.1),
            flexure_joint(50_000.0),
        );
        let options = modal_options(vec![
            (
                "boundary_conditions".to_string(),
                Value::List(vec![fixed_support("x_min")]),
            ),
            (
                "reference_direction".to_string(),
                Value::Vector(vec![Value::Real(1.0), Value::Real(0.0), Value::Real(0.0)]),
            ),
        ]);
        let data = solved_mechanism_modal_result(mech, options);

        let modes = match data.fields.get("modes") {
            Some(Value::List(m)) => m,
            other => panic!("modes must be a List; got {other:?}"),
        };
        assert_eq!(
            modes.len(),
            2,
            "the n_dof = 2 solve must return both modes, or the per-mode Undef \
             checks below are vacuous"
        );
        for (i, mode) in modes.iter().enumerate() {
            let fields = match mode {
                Value::StructureInstance(d) if d.type_name == "Mode" => &d.fields,
                other => panic!("modes[{i}] must be a Mode; got {other:?}"),
            };
            assert!(
                matches!(
                    fields.get("frequency"),
                    Some(Value::Scalar { si_value, dimension })
                        if *dimension == DimensionVector::FREQUENCY
                            && si_value.is_finite()
                            && *si_value > 0.0
                ),
                "mode {i} frequency must stay a finite, positive Scalar<Frequency>; \
                 got {:?}",
                fields.get("frequency"),
            );
            assert!(
                matches!(fields.get("damping_ratio"), Some(Value::Real(_))),
                "mode {i} damping_ratio must stay a populated Real; got {:?}",
                fields.get("damping_ratio"),
            );
            assert_eq!(
                fields.get("shape"),
                Some(&Value::Undef),
                "mode {i} shape: the lumped model has no per-node displacement field"
            );
            assert_eq!(
                fields.get("participation_mass"),
                Some(&Value::Undef),
                "mode {i} participation_mass: the lumped DOFs carry no direction to \
                 project onto reference_direction"
            );
        }
        assert_eq!(
            data.fields.get("boundary_conditions"),
            Some(&Value::Undef),
            "ModalResult.boundary_conditions: the lumped solve applies no Support, \
             so neither `[]` nor an echo of the caller's list is honest"
        );
    }

    /// Task #7012: `ModalResult.mass_matrix_norm` / `stiffness_matrix_norm`
    /// are the Frobenius norms of the PHYSICAL lumped M and K, excluding the
    /// n_dof = 1 anchor DOF. Both matrices are diagonal and
    /// ‖diag(d)‖_F = √(Σ d_i²) exactly, so each expectation is that closed
    /// form and the 1e-12 relative band only absorbs fp associativity.
    #[test]
    fn mechanism_modal_reports_lumped_matrix_norms() {
        fn norms(mech: Value) -> (f64, f64) {
            let data = solved_mechanism_modal_result(mech, struct_instance("ModalOptions", vec![]));
            let real = |name: &str| match data.fields.get(name) {
                Some(Value::Real(v)) => *v,
                other => panic!("{name} must be a Real; got {other:?}"),
            };
            (real("mass_matrix_norm"), real("stiffness_matrix_norm"))
        }
        fn assert_rel_close(label: &str, got: f64, expected: f64) {
            let rel = (got - expected).abs() / expected;
            assert!(
                rel <= 1e-12,
                "{label}: got {got}, expected {expected} (relative error {rel:.3e})"
            );
        }

        // Case A — n_dof = 1, the anchor-pad path. The padded pencil's norms
        // would be √(0.5² + 1²) ≈ 1.118 and ≈ 2e11 (λ_anchor = max(k/m, 1)·1e8).
        let (mass_norm, stiffness_norm) = norms(one_body_mechanism(
            mass_props_solid(0.5),
            flexure_joint(1_000.0),
        ));
        assert_rel_close("Case A mass_matrix_norm", mass_norm, 0.5);
        assert_rel_close("Case A stiffness_matrix_norm", stiffness_norm, 1_000.0);

        // Case B — n_dof = 2, the direct solve.
        let (mass_norm, stiffness_norm) = norms(two_body_mechanism(
            mass_props_solid(2.0),
            flexure_joint(1_000.0),
            mass_props_solid(0.1),
            flexure_joint(50_000.0),
        ));
        assert_rel_close(
            "Case B mass_matrix_norm",
            mass_norm,
            (2.0_f64 * 2.0 + 0.1 * 0.1).sqrt(),
        );
        assert_rel_close(
            "Case B stiffness_matrix_norm",
            stiffness_norm,
            (1_000.0_f64 * 1_000.0 + 50_000.0 * 50_000.0).sqrt(),
        );

        // Case C — a rigid joint stores no K entry, so ‖K‖ = 0 is measured,
        // not a fake; ‖M‖ keeps the case from passing on an all-zero result.
        let (mass_norm, stiffness_norm) =
            norms(one_body_mechanism(mass_props_solid(0.5), rigid_joint()));
        assert_rel_close("Case C mass_matrix_norm", mass_norm, 0.5);
        assert_eq!(
            stiffness_norm, 0.0,
            "Case C: a rigid joint contributes no stiffness, so ‖K‖ must be exactly 0"
        );
    }

    /// Task #6875 step-5 (RED → GREEN in step-6): an unrecognised
    /// `DampingDescriptor` refinement must be reported, never silently zeroed.
    ///
    /// The original `(α, β)`-only read discriminated on the runtime `type_name`
    /// and returned `(0.0, 0.0)` for *anything* that is not `RayleighDamping` —
    /// correct for `NoDamping` (genuinely undamped) but silently wrong for a
    /// descriptor the trampoline simply does not implement. Routing the
    /// mechanism path through that lossy view alone would reproduce the
    /// INV-SF-3 silent-failure shape one descriptor later, so the seam was
    /// split: `classify_damping` carries an explicit `Unsupported(type_name)`
    /// classification that the producer turns into a coded warning. (The lossy
    /// view itself, `extract_damping`, was deleted by the #6878 amendment pass
    /// once no production caller remained.)
    ///
    /// Case B is what makes the warning a signal rather than noise: the
    /// supported descriptors must stay completely silent. Case D covers the
    /// `DampingKind::Material` arm, which is UNDEFINED rather than merely
    /// unimplemented on this path and must not partially apply its `extra`
    /// companion.
    ///
    /// FIXTURE RETARGETED, task #6878. This test originally used the literal
    /// `"MaterialDamping"` as its stand-in for an unimplemented descriptor,
    /// because the damped-modal-bonded-heterogeneous capability manifest
    /// (`docs/prds/v0_6/`, §β) named it as the next one to land. #6878 LANDED
    /// it: `classify_damping` now has a `MaterialDamping` arm, so that literal
    /// would classify as `Material` and this test would go red on Case A and
    /// Case C — not because the fallthrough broke, but because the fixture
    /// stopped being a fallthrough. The type_name is therefore now
    /// `"HystereticDamping"`, which stays genuinely unimplemented. Every
    /// assertion and the test's purpose are unchanged: it pins the
    /// `Unsupported` fallthrough and the `W_MechanismModalUnsupportedDamping`
    /// warning, and both survive #6878 intact (the mechanism path's
    /// `Material` arm deliberately keeps emitting that same warning — see
    /// [`run_mechanism_modal`]). A future task that implements
    /// `HystereticDamping` must retarget this fixture again, not delete it.
    #[test]
    fn mechanism_modal_warns_on_unsupported_damping_descriptor() {
        /// Drive the trampoline, asserting a Completed outcome, and return the
        /// `ModalResult` fields plus the diagnostics.
        fn run(mech: Value, options: Value) -> (Box<StructureInstanceData>, Vec<Diagnostic>) {
            let value_inputs = vec![mech, options];
            let outcome = solve_mechanism_modal_trampoline(
                &value_inputs,
                &[],
                &Value::Undef,
                None,
                &CancellationHandle::new(),
            );
            let ComputeOutcome::Completed {
                result,
                diagnostics,
                ..
            } = outcome
            else {
                panic!("expected Completed outcome");
            };
            match result {
                Value::StructureInstance(d) => (d, diagnostics),
                other => panic!("expected ModalResult StructureInstance, got {other:?}"),
            }
        }

        const CODE: &str = "W_MechanismModalUnsupportedDamping";

        // ── Case A: a descriptor this trampoline does not implement ──────────
        {
            let unsupported = struct_instance(
                "HystereticDamping",
                vec![("loss_factor".to_string(), Value::Real(0.02))],
            );
            let options = modal_options(vec![("damping".to_string(), unsupported.clone())]);
            let mech = one_body_mechanism(mass_props_solid(0.5), flexure_joint(1_000.0));
            let (data, diagnostics) = run(mech, options);

            // A merely-unsupported descriptor must not abort the solve — the
            // frequencies are still correct, only the damping intent is dropped.
            assert!(
                !diagnostics.iter().any(|d| d.severity == Severity::Error),
                "Case A: an unsupported descriptor must not produce an Error; \
                 got {diagnostics:?}",
            );

            let coded: Vec<&Diagnostic> = diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Warning && d.message.contains(CODE))
                .collect();
            assert_eq!(
                coded.len(),
                1,
                "Case A: expected exactly one {CODE} Warning; got {diagnostics:?}",
            );

            // The author must be able to locate the dropped intent, so the
            // offending descriptor's runtime type name appears in the message
            // (mirroring the body-index naming in W_MechanismModalRotationalDOF).
            assert!(
                coded[0].message.contains("HystereticDamping"),
                "Case A: the warning must name the offending descriptor type so \
                 the author can locate the dropped intent; got: {}",
                coded[0].message,
            );

            // The degrade must stay honest downstream: ζ really is 0 (we did not
            // apply the descriptor), and the descriptor is echoed back verbatim
            // rather than swallowed.
            let modes = match data.fields.get("modes") {
                Some(Value::List(m)) => m,
                other => panic!("Case A: modes must be a List; got {other:?}"),
            };
            assert!(!modes.is_empty(), "Case A: must return ≥ 1 mode");
            for (i, mode) in modes.iter().enumerate() {
                let m = match mode {
                    Value::StructureInstance(d) => d,
                    other => panic!("Case A: modes[{i}] must be a Mode; got {other:?}"),
                };
                assert_eq!(
                    m.fields.get("damping_ratio"),
                    Some(&Value::Real(0.0)),
                    "Case A: an unsupported descriptor must report ζ = 0 for \
                     mode {i} — the warning is what makes that honest",
                );
            }
            assert_eq!(
                data.fields.get("damping"),
                Some(&unsupported),
                "Case A: ModalResult.damping must echo the unsupported \
                 descriptor verbatim — it is reported back, never swallowed"
            );
        }

        // ── Case B: the supported set must stay SILENT ───────────────────────
        // Without this, the warning would be noise rather than signal.
        {
            let supported = [
                (
                    "RayleighDamping",
                    modal_options(vec![("damping".to_string(), rayleigh_damping(0.0, 1e-4))]),
                ),
                (
                    "NoDamping",
                    modal_options(vec![(
                        "damping".to_string(),
                        struct_instance("NoDamping", vec![]),
                    )]),
                ),
                ("absent", struct_instance("ModalOptions", vec![])),
            ];
            for (label, options) in supported {
                let mech = one_body_mechanism(mass_props_solid(0.5), flexure_joint(1_000.0));
                let (_data, diagnostics) = run(mech, options);
                assert!(
                    !diagnostics.iter().any(|d| d.message.contains(CODE)),
                    "Case B/{label}: a supported damping descriptor must emit no \
                     {CODE} diagnostic; got {diagnostics:?}",
                );
            }
        }

        // ── Case C: the classifier seam's own contract ───────────────────────
        // `classify_damping` is the single extension point both producers
        // inherit; pin its four classifications directly so a future descriptor
        // arm has one obvious place to land.
        {
            assert!(
                matches!(
                    classified(&modal_options(vec![(
                        "damping".to_string(),
                        rayleigh_damping(0.5, 1e-6),
                    )])),
                    DampingKind::Rayleigh { alpha, beta } if alpha == 0.5 && beta == 1e-6
                ),
                "Case C: a RayleighDamping descriptor must classify as \
                 Rayleigh carrying its (α, β)"
            );
            assert!(
                matches!(
                    classified(&modal_options(vec![(
                        "damping".to_string(),
                        struct_instance("NoDamping", vec![]),
                    )])),
                    DampingKind::NoDamping
                ),
                "Case C: an explicit NoDamping marker must classify distinctly \
                 from an absent field — both are silent, but they are different \
                 author intents"
            );
            assert!(
                matches!(
                    classified(&struct_instance("ModalOptions", vec![])),
                    DampingKind::Absent
                ),
                "Case C: a missing damping field must classify as Absent"
            );
            assert!(
                matches!(classified(&Value::Undef), DampingKind::Absent),
                "Case C: a non-StructureInstance options value must classify as \
                 Absent, not Unsupported"
            );
            match classified(&modal_options(vec![(
                "damping".to_string(),
                struct_instance(
                    "HystereticDamping",
                    vec![("loss_factor".to_string(), Value::Real(0.02))],
                ),
            )])) {
                DampingKind::Unsupported(type_name) => assert_eq!(
                    type_name, "HystereticDamping",
                    "Case C: Unsupported must carry the offending runtime \
                     type_name so the producer can name it in a diagnostic"
                ),
                other => panic!(
                    "Case C: an unimplemented DampingDescriptor refinement must \
                     classify as Unsupported, got {other:?}"
                ),
            }

            // The FEA seam must be bit-for-bit unchanged — asserted at the
            // PRODUCTION altitude. This block previously pinned the test-only
            // `extract_damping` view; the #6878 amendment pass deleted that
            // helper (a `#[cfg(test)]` fn is compiled out of the shipped build,
            // so a "seam unchanged" claim written against it is a claim about
            // test-only code). `plan_modal_damping` is what `run_modal_analysis`
            // actually consumes, so the same four inputs are re-asserted there:
            // every pre-#6878 descriptor must plan to ζ_material = 0 with
            // exactly the (α, β) the classifier carried, and silently.
            //
            // The material argument is passed as `Value::Undef` on purpose: none
            // of these four descriptors reads it, so this also pins that a
            // non-`MaterialDamping` solve never rejects on the material.
            let plan_of = |options: Value| match plan_modal_damping(&options, &Value::Undef) {
                Ok((plan, diagnostics)) => {
                    assert!(
                        diagnostics.is_empty(),
                        "Case C: a pre-#6878 descriptor must plan silently; \
                         got {diagnostics:?}"
                    );
                    plan
                }
                Err(_) => panic!(
                    "Case C: a pre-#6878 descriptor must never be rejected, \
                     whatever the material"
                ),
            };
            assert_eq!(
                plan_of(modal_options(vec![(
                    "damping".to_string(),
                    rayleigh_damping(0.5, 1e-6),
                )])),
                ModalDampingPlan {
                    zeta_material: 0.0,
                    alpha: 0.5,
                    beta: 1e-6,
                },
                "Case C: RayleighDamping must still plan to its (α, β) with no \
                 material term"
            );
            assert_eq!(
                plan_of(modal_options(vec![(
                    "damping".to_string(),
                    struct_instance("NoDamping", vec![]),
                )])),
                UNDAMPED_PLAN,
                "Case C: NoDamping must still plan to the undamped triple"
            );
            assert_eq!(
                plan_of(modal_options(vec![])),
                UNDAMPED_PLAN,
                "Case C: an absent damping field must still plan to the \
                 undamped triple"
            );
            assert_eq!(
                plan_of(Value::Undef),
                UNDAMPED_PLAN,
                "Case C: a non-struct options value must still plan to the \
                 undamped triple"
            );
        }

        // ── Case D: `MaterialDamping` on the mechanism path ──────────────────
        // Added in the #6878 amendment pass. Case A's fixture was retargeted
        // off the literal "MaterialDamping" (see the doc comment above), which
        // removed the only value in the repo that reached
        // `run_mechanism_modal`'s `DampingKind::Material` arm — leaving that
        // arm's warning body and its `(0.0, 0.0)` return untested, on the very
        // producer whose loud-degrade contract this test exists to pin.
        //
        // The declared `extra` companion is a RayleighDamping the mechanism path
        // could evaluate perfectly well. Not applying it is the arm's stated
        // contract: reporting PART of a declared additive total while looking
        // like a successful solve is a strictly worse silent-failure shape than
        // reporting 0 under a loud warning. Clause (iii) is what pins that
        // choice — it would fail if a future edit "helpfully" honoured `extra`.
        {
            let material_damping = struct_instance(
                "MaterialDamping",
                vec![("extra".to_string(), rayleigh_damping(0.0, 1e-4))],
            );
            let options = modal_options(vec![("damping".to_string(), material_damping.clone())]);
            let mech = one_body_mechanism(mass_props_solid(0.5), flexure_joint(1_000.0));
            let (data, diagnostics) = run(mech, options);

            // (i) A descriptor that is UNDEFINED here — a lumped model has no
            // elements and so no modal strain energy to weight — still must not
            // abort the solve. The frequencies are unaffected by damping.
            assert!(
                !diagnostics.iter().any(|d| d.severity == Severity::Error),
                "Case D: MaterialDamping must degrade with a Warning, not an \
                 Error — the eigensolve itself is unaffected; got {diagnostics:?}",
            );

            // (ii) EXACTLY ONE coded Warning, naming the descriptor. Same code
            // as Case A: from the author's seat both are "this path does not
            // implement your descriptor", so they are deliberately one family
            // rather than two codes to learn.
            let coded: Vec<&Diagnostic> = diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Warning && d.message.contains(CODE))
                .collect();
            assert_eq!(
                coded.len(),
                1,
                "Case D: expected exactly one {CODE} Warning; got {diagnostics:?}",
            );
            assert!(
                coded[0].message.contains("MaterialDamping"),
                "Case D: the warning must name the offending descriptor type; \
                 got: {}",
                coded[0].message,
            );

            // (iii) THE CONTRACT: the declared `extra` companion is deliberately
            // NOT partially applied. Every ζ is exactly 0, not the β·ω/2 the
            // companion alone would give.
            let modes = match data.fields.get("modes") {
                Some(Value::List(m)) => m,
                other => panic!("Case D: modes must be a List; got {other:?}"),
            };
            assert!(!modes.is_empty(), "Case D: must return ≥ 1 mode");
            for (i, mode) in modes.iter().enumerate() {
                let m = match mode {
                    Value::StructureInstance(d) => d,
                    other => panic!("Case D: modes[{i}] must be a Mode; got {other:?}"),
                };
                assert_eq!(
                    m.fields.get("damping_ratio"),
                    Some(&Value::Real(0.0)),
                    "Case D: mode {i} must report ζ = 0 EXACTLY. The declared \
                     `extra: RayleighDamping(β = 1e-4)` is honourable on this \
                     path in isolation, so a nonzero ζ here means the arm \
                     partially applied a declared additive total — reporting \
                     half an intent under the guise of a successful solve.",
                );
            }

            // (iv) The descriptor is echoed back verbatim, never swallowed —
            // the warning tells the author it was dropped, and the echo lets
            // them confirm what the solver actually saw.
            assert_eq!(
                data.fields.get("damping"),
                Some(&material_damping),
                "Case D: ModalResult.damping must echo the MaterialDamping \
                 descriptor verbatim, including its `extra` companion"
            );
        }
    }

    /// step-1 (RED → GREEN in step-2): `frequency_ascending_order` returns the
    /// permutation that sorts frequencies ascending — the same reorder the
    /// :454-457 debug_assert exists to enforce after `eigensolve_modal` applies
    /// it via `permute_by`.
    #[test]
    fn frequency_ascending_order_sorts_finite_frequencies_ascending() {
        let freqs = [2.0, 1.0, 3.0];
        let order = super::frequency_ascending_order(&freqs)
            .expect("all-finite input must return Some(order)");
        let sorted: Vec<f64> = order.iter().map(|&i| freqs[i]).collect();
        assert_eq!(sorted, vec![1.0, 2.0, 3.0]);

        // Already-ascending input must yield the identity order.
        let ascending = [1.0, 2.0, 3.0];
        let identity_order = super::frequency_ascending_order(&ascending)
            .expect("all-finite input must return Some(order)");
        assert_eq!(identity_order, vec![0, 1, 2]);

        // Equal-frequency modes must retain their original relative order.
        // The comment above eigensolve_modal's resort call relies on this
        // stable-sort contract ("A stable sort by frequency is a no-op in
        // the normal case") — an unstable sort could still produce an
        // ascending-value permutation while swapping tied modes, which this
        // assertion (checking the order itself, not just the sorted values)
        // would catch and a value-only check would not.
        let with_ties = [1.0, 1.0, 0.5];
        let tie_order = super::frequency_ascending_order(&with_ties)
            .expect("all-finite input must return Some(order)");
        assert_eq!(
            tie_order,
            vec![2, 0, 1],
            "equal-frequency entries (indices 0 and 1) must keep their \
             original relative order after the ascending resort (stable sort)"
        );
    }

    /// step-3 (RED → GREEN in step-4): a non-finite frequency must fail
    /// closed — `frequency_ascending_order` skips the resort (returns
    /// `None`, so the caller preserves the eigensolver's own ascending-|λ|
    /// order instead of resorting around the NaN) and emits a WARN, rather
    /// than letting `partial_cmp(...).unwrap_or(Ordering::Equal)` silently
    /// treat NaN as equal-to-everything and scramble the ascending-
    /// frequency order this resort exists to guarantee.
    #[test]
    fn frequency_ascending_order_skips_resort_and_warns_on_non_finite() {
        use reify_test_support::warn_capturing_subscriber;

        let (subscriber, capture) = warn_capturing_subscriber();

        tracing::subscriber::with_default(subscriber, || {
            let order = super::frequency_ascending_order(&[1.0, f64::NAN, 2.0]);
            assert!(
                order.is_none(),
                "non-finite frequency must skip the resort (None), so the \
                 caller preserves the eigensolver's own order rather than \
                 scrambling it around the NaN"
            );
        });

        capture.assert_count_and_any_message_contains(1, "non-finite");
    }

    /// suggestion 1 (robustness, amendment pass): when
    /// `frequency_ascending_order` fail-closes, `eigensolve_modal` must
    /// surface the pathology structurally on `ModalCoreResult.diagnostics`
    /// (not only via the transient WARN log tested above) so a caller
    /// inspecting the result — rather than log output — can detect it.
    #[test]
    fn non_finite_frequency_diagnostic_flags_the_pathology_as_a_warning() {
        let diag = super::non_finite_frequency_diagnostic(5);
        assert!(
            diag.severity == Severity::Warning
                && diag.message.starts_with("W_ModalNonFiniteFrequency"),
            "expected a W_ModalNonFiniteFrequency warning; got {diag:?}"
        );
        assert!(
            diag.message.contains('5'),
            "diagnostic should name the solved-mode count for context; got {diag:?}"
        );
    }
}
