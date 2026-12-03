//! Shell-element stiffness assembly for the Reissner-Mindlin MITC3 shell.
//!
//! # PRD reference
//!
//! `docs/prds/v0_4/structural-analysis-shells.md` task T6.
//!
//! # Overview
//!
//! Computes the per-element 18×18 stiffness matrix for a three-node
//! Reissner-Mindlin shell element under a constant-thickness isotropic
//! linear-elastic constitutive law. Through-thickness integration is
//! closed-form; element K is assembled in a local mid-surface frame and then
//! rotated into the global frame so it is ready for the global sparse-assembly
//! consumer (PRD T#11). Output is a [`crate::assembly::ElementStiffness`]
//! with `n_dofs = 18`.
//!
//! # Shear-locking mitigation: MITC3 assumed-strain field
//!
//! Transverse-shear locking is eliminated via the mixed interpolation of
//! tensorial components (MITC) technique: covariant shear strains are sampled
//! at three edge-midpoint tying points (A, B, C) and blended via the affine
//! formula from `Mitc3Plus::interpolate_assumed_shear`. This corresponds to
//! the **MITC3** formulation (Bathe & Dvorkin 1985). The sampled covariant
//! shear is [`crate::shell_kinematics::ShellKinematics::covariant_shear_b`],
//! which carries the in-plane metric, so both flat kernels hold rigid modes,
//! constant shear and Euler-Bernoulli thickness scaling on any flat triangle
//! (`tests/flat_shell_shear_locking.rs`).
//!
//! # `shell_element_stiffness` is bare MITC3; the MITC3+ sibling is below
//!
//! [`shell_element_stiffness`] is the bare-MITC3 baseline (edge-midpoint
//! assumed shear, no bubble). The genuine flat-facet **MITC3+** element of
//! Bathe & Lee 2014 lives in the sibling [`shell_element_stiffness_mitc3_plus`]
//! (task 3392); the two are kept side by side so the two assumed-shear fields
//! can be compared on identical geometry.
//!
//! ## What the cubic bubble does — and does not — do on a flat facet
//!
//! The "+" of MITC3+ is a cubic rotation bubble `f_b = ξη(1−ξ−η)`. On a flat,
//! constant-Jacobian facet this bubble is **inert in BOTH coupling blocks**:
//!
//! - **Bending** (task 3349): the bending cross-coupling `K_NB^bend =
//!   ∫ B_b_nodal^T · D · B_b_bubble dA` is identically zero because `f_b`
//!   vanishes on all three edges, so `∫∫ ∂f_b/∂x dA = ∮ f_b · n_x ds = 0` by the
//!   divergence theorem (likewise ∂/∂y). This is the correct-but-narrow result:
//!   it kills a *bending* bubble on a flat facet only.
//! - **Transverse shear** (esc-3392 corrected resolution; DD#2 retracted): the
//!   shear cross-coupling `K_NB^shear` is *also* identically zero on a flat
//!   facet — re-deriving the flat-facet covariant-shear kinematics shows the
//!   bubble does not enter the assumed shear by value or by gradient there.
//!
//! It does **not** follow that MITC3+ needs curved geometry. On a flat facet the
//! MITC3+ assumed transverse-shear field is entirely **nodal**: the three-node
//! covariant shear is sampled at six *interior* tying points A–F and
//! re-interpolated via Eq. 9
//! ([`crate::elements::mitc3_plus::Mitc3Plus::interpolate_assumed_shear_mitc3_plus`]),
//! a softer field than the bare edge-midpoint Eq. 5. The bubble (carried through
//! the retained 20×20 skeleton + 2×2 condensation, a no-op here since `K_NB = 0`)
//! enriches bending only and becomes live in shear/membrane on the curved
//! director substrate of task 4068 (its ANS-membrane companion is task 4065).
//! See the doc comment on
//! [`shell_element_stiffness_mitc3_plus`] for the full block breakdown.

use crate::assembly::ElementStiffness;
use crate::constitutive::IsotropicElastic;
use crate::elements::shell_drilling::accumulate_drilling_k;
use crate::elements::shell_frame::{
    ShellSection, build_shell_frame, membrane_node_pair_block, plane_stress_d, rotate_blockdiag,
};

// --- Element-size constants (full-path initializers; no `use`, so the shared
// helpers below can size their array signatures without a redundant import). ---

/// Total element DOFs (18), used by the shared local→global / symmetrize helpers.
const NDOF_ELEM: usize = crate::elements::mitc3_plus::Mitc3Plus::N_DOFS;
/// DOFs per node (6).
const NDP_ELEM: usize = crate::elements::mitc3_plus::Mitc3Plus::N_DOFS_PER_NODE;
/// Lagrangian nodes per element (3).
const NN_ELEM: usize = crate::elements::mitc3_plus::Mitc3Plus::N_NODES;
/// Uncondensed DOFs (20): the 18 nodal DOFs plus the two bubble rotations.
const NU_ELEM: usize = crate::elements::mitc3_plus::Mitc3Plus::N_DOFS_UNCONDENSED;
/// Uncondensed column of the Δβ_x bubble rotation (18).
const BX: usize = NDOF_ELEM;
/// Uncondensed column of the Δβ_y bubble rotation (19).
const BY: usize = NDOF_ELEM + 1;

/// Accumulate the membrane block `Bₘᵀ·(t·D)·Bₘ·A` into the nodal DOFs of `k`.
///
/// Shared verbatim by the bare-MITC3 [`shell_element_stiffness`] and the MITC3+
/// [`shell_element_stiffness_mitc3_plus`]: membrane is identical in both
/// formulations and touches only the 18 nodal DOFs, so this is generic over the
/// matrix size `N ∈ {18 (bare), 20 (MITC3+ uncondensed)}`. Sharing one body
/// makes the "membrane is bit-identical to bare MITC3" guarantee structural
/// rather than a property of two copies staying in lockstep.
///
/// The per-node-pair strain-displacement core is delegated to
/// [`membrane_node_pair_block`] (per-node DOF stride 6 here; the CST membrane
/// element reuses the same core at stride 3), so the inner triple-product is
/// bit-identical across both element kinds.
///
/// `t_dpl` is the pre-scaled `t · D_pl`; `dn` are the constant shape gradients.
#[inline]
#[allow(clippy::needless_range_loop)]
fn accumulate_membrane_k<const N: usize>(
    k: &mut [[f64; N]; N],
    dn: &[[f64; 2]; NN_ELEM],
    t_dpl: &[[f64; 3]; 3],
    area: f64,
) {
    for ni in 0..NN_ELEM {
        for nj in 0..NN_ELEM {
            let doi = [NDP_ELEM * ni, NDP_ELEM * ni + 1];
            let doj = [NDP_ELEM * nj, NDP_ELEM * nj + 1];
            let blk = membrane_node_pair_block(dn[ni], dn[nj], t_dpl);
            for a in 0..2 {
                for b in 0..2 {
                    k[doi[a]][doj[b]] += blk[a][b] * area;
                }
            }
        }
    }
}

/// Accumulate the nodal bending block `B_bᵀ·(t³/12·D)·B_b·A` into the rotational
/// nodal DOFs of `k`.
///
/// Shared verbatim by both element variants (the MITC3+ nodal bending K_NN is
/// bit-identical to bare MITC3); generic over `N ∈ {18, 20}` for the same reason
/// as [`accumulate_membrane_k`]. `t3_dpl` is the pre-scaled `t³/12 · D_pl`.
///
/// This assembles the **nodal** bending only; the MITC3+ bubble bending
/// self-term `K_BB^bend` is variant-specific and stays in
/// [`shell_element_stiffness_mitc3_plus`].
#[inline]
#[allow(clippy::needless_range_loop)]
fn accumulate_bending_k_nodal<const N: usize>(
    k: &mut [[f64; N]; N],
    dn: &[[f64; 2]; NN_ELEM],
    t3_dpl: &[[f64; 3]; 3],
    area: f64,
) {
    for ni in 0..NN_ELEM {
        for nj in 0..NN_ELEM {
            let doi = [NDP_ELEM * ni + 3, NDP_ELEM * ni + 4];
            let doj = [NDP_ELEM * nj + 3, NDP_ELEM * nj + 4];
            let bbi = [[0.0, -dn[ni][0]], [dn[ni][1], 0.0], [dn[ni][0], -dn[ni][1]]];
            let bbj = [[0.0, -dn[nj][0]], [dn[nj][1], 0.0], [dn[nj][0], -dn[nj][1]]];
            for a in 0..2 {
                for b in 0..2 {
                    let mut v = 0.0;
                    for rr in 0..3 {
                        for s in 0..3 {
                            v += bbi[rr][a] * t3_dpl[rr][s] * bbj[s][b];
                        }
                    }
                    k[doi[a]][doj[b]] += v * area;
                }
            }
        }
    }
}

/// Average the upper and lower triangles of an 18×18 local matrix in place.
///
/// Each B^T·D·B contribution is symmetric in form, so the two triangles agree to
/// within floating-point rounding; averaging (rather than copying one triangle)
/// minimises the residual asymmetry. Shared by both element variants.
#[inline]
#[allow(clippy::needless_range_loop)]
fn symmetrize_in_place(k_loc: &mut [[f64; NDOF_ELEM]; NDOF_ELEM]) {
    for a in 0..NDOF_ELEM {
        for b in (a + 1)..NDOF_ELEM {
            let m = 0.5 * (k_loc[a][b] + k_loc[b][a]);
            k_loc[a][b] = m;
            k_loc[b][a] = m;
        }
    }
}

/// Accumulate the flat-facet bubble bending self-stiffness
/// `K_BB = Σ B_bubᵀ·(t³/12·D_pl)·B_bub·w·det2` into the `(BX, BY)` block of `k`,
/// summed over the six MITC3+ interior tying points (weights sum to the
/// reference-triangle area 1/2; `× det2` maps to physical area).
///
/// `inv_t` / `det2` are the flat mid-surface J2⁻ᵀ and Jacobian determinant and
/// `t3_dpl` is the pre-scaled `t³/12 · D_pl`. The six-point sum preserves positive
/// definiteness but is NOT an exact rule for the degree-4 integrand
/// `∇f_b·D_b·∇f_b`. Its value reaches `K*` only through [`condense_bubble`], and
/// only where `K_NB ≡ 0`, so the correction is zero whatever it is; the curved
/// bubble-active degenerate path accumulates its own consistent `K_BB`.
#[inline]
#[allow(clippy::needless_range_loop)]
fn accumulate_bubble_k_bb(
    k: &mut [[f64; NU_ELEM]; NU_ELEM],
    inv_t: &[[f64; 2]; 2],
    det2: f64,
    t3_dpl: &[[f64; 3]; 3],
) {
    use crate::elements::mitc3_plus::Mitc3Plus;
    let interior = Mitc3Plus.interior_tying_points();
    let w_ref = 0.5 / (interior.len() as f64);
    for tp in interior.iter() {
        let g_ref = Mitc3Plus.bubble_grad_at(tp.coord);
        // physical bubble gradient = J2⁻ᵀ · ∇_ref f_b
        let fbx = inv_t[0][0] * g_ref[0] + inv_t[0][1] * g_ref[1];
        let fby = inv_t[1][0] * g_ref[0] + inv_t[1][1] * g_ref[1];
        // bubble bending B columns (Δβ_x, Δβ_y), same κ convention as nodal θ_x/θ_y
        let bb = [[0.0, -fbx], [fby, 0.0], [fbx, -fby]];
        for a in 0..2 {
            for b in 0..2 {
                let mut v = 0.0;
                for rr in 0..3 {
                    for s in 0..3 {
                        v += bb[rr][a] * t3_dpl[rr][s] * bb[s][b];
                    }
                }
                let ca = if a == 0 { BX } else { BY };
                let cb = if b == 0 { BX } else { BY };
                k[ca][cb] += v * w_ref * det2;
            }
        }
    }
}

/// Whether the nodal↔bubble coupling blocks `K_NB` / `K_BN` of `k` are all
/// `+0.0` bit patterns, i.e. never written.
fn bubble_coupling_is_bit_zero(k: &[[f64; NU_ELEM]; NU_ELEM]) -> bool {
    (0..NDOF_ELEM).all(|i| {
        k[i][BX].to_bits() == 0
            && k[i][BY].to_bits() == 0
            && k[BX][i].to_bits() == 0
            && k[BY][i].to_bits() == 0
    })
}

/// Statically condense the two bubble DOFs out of a 20×20 uncondensed matrix:
/// `K* = K_NN − K_NB · K_BB⁻¹ · K_BN` (18×18), with the closed-form 2×2 inverse.
///
/// Guard: when `K_BB` is singular or near-singular — `k00·k11 ≤ 0`, or
/// `det(K_BB) ≤ 1e-14·k00·k11` (about seven orders of safety margin) — the
/// inverse is replaced by zero, so the correction vanishes and `K* = K_NN`. That
/// fallback is conservative (no softening, the same as the inert flat path) and
/// keeps a near-zero determinant from producing a huge or non-finite Schur
/// correction. It arises where `K_BB` itself degenerates — e.g. a bending scale
/// `t³/12` that underflows to zero — or on a nearly-flat element that narrowly
/// passed the parallel-director test, with `K_NB ≈ 0` and `det(K_BB) ≈ 0` at once.
#[allow(clippy::needless_range_loop)]
fn condense_bubble(k: &[[f64; NU_ELEM]; NU_ELEM]) -> [[f64; NDOF_ELEM]; NDOF_ELEM] {
    let k_bb = [[k[BX][BX], k[BX][BY]], [k[BY][BX], k[BY][BY]]];
    let det_bb = k_bb[0][0] * k_bb[1][1] - k_bb[0][1] * k_bb[1][0];
    let k_bb_diag_prod = k_bb[0][0] * k_bb[1][1];
    let inv_bb = if k_bb_diag_prod > 0.0 && det_bb > 1e-14 * k_bb_diag_prod {
        [
            [k_bb[1][1] / det_bb, -k_bb[0][1] / det_bb],
            [-k_bb[1][0] / det_bb, k_bb[0][0] / det_bb],
        ]
    } else {
        [[0.0_f64; 2]; 2]
    };
    let mut k_loc = [[0.0_f64; NDOF_ELEM]; NDOF_ELEM];
    for i in 0..NDOF_ELEM {
        let nb_i = [k[i][BX], k[i][BY]]; // K_NB row i
        for j in 0..NDOF_ELEM {
            let bn_j = [k[BX][j], k[BY][j]]; // K_BN col j
            let mut corr = 0.0;
            for p in 0..2 {
                for q in 0..2 {
                    corr += nb_i[p] * inv_bb[p][q] * bn_j[q];
                }
            }
            k_loc[i][j] = k[i][j] - corr;
        }
    }
    k_loc
}

/// Pack an 18×18 element matrix into an [`ElementStiffness`], row-major
/// (`data[i * 18 + j] = k[i][j]`). A bit-exact copy: no arithmetic touches the
/// entries, so signed zeros survive.
fn pack_element_stiffness(k: &[[f64; NDOF_ELEM]; NDOF_ELEM]) -> ElementStiffness {
    ElementStiffness {
        n_dofs: NDOF_ELEM,
        data: k.iter().flatten().copied().collect(),
    }
}

/// Rotate a local-frame 18×18 shell element matrix into the global frame:
/// `K_glob[a..a+3, b..b+3] = Rᵀ · K_loc[a..a+3, b..b+3] · R`.
///
/// Thin wrapper over [`rotate_blockdiag`] at `N = NDOF_ELEM` (the `2·N_NODES`
/// three-DOF displacement/rotation blocks). Shared verbatim by both shell
/// variants — the only thing that differs between bare MITC3 and MITC3+ is the
/// transverse-shear treatment that produced `k_loc`, not this rotation.
#[inline]
fn rotate_local_to_global(
    k_loc: &[[f64; NDOF_ELEM]; NDOF_ELEM],
    r: &[[f64; 3]; 3],
) -> [[f64; NDOF_ELEM]; NDOF_ELEM] {
    rotate_blockdiag::<NDOF_ELEM>(k_loc, r)
}

/// Compute the 18×18 element stiffness matrix for a MITC3 shell element.
///
/// `nodes` are the three physical vertex positions in global coordinates.
/// `thickness` is the constant shell thickness `t`.
/// `material` is the isotropic linear-elastic constitutive law.
///
/// Returns an [`ElementStiffness`] with `n_dofs = 18`. DOF ordering is
/// `6 · node_idx + i` with `i ∈ {0..5}` for `(u_x, u_y, u_z, θ_x, θ_y, θ_z)`.
///
/// **Drilling rotation.** The rotation about the element normal (local `θ_z`,
/// rows/columns 5, 11, 17 of K_local) has no MITC3 stiffness of its own; the
/// element carries the facet-normal drilling stabilization of
/// `crate::elements::shell_drilling`, which ties it to the membrane in-plane
/// rotation, so only the six rigid-body modes are zero-energy.
///
/// # Contributions
///
/// K = K_membrane + K_bending + K_shear + K_drilling, assembled in local
/// mid-surface frame then rotated into global:
/// `K_global[a..a+3, b..b+3] = Rᵀ · K_local[...] · R`.
#[allow(clippy::needless_range_loop)]
pub fn shell_element_stiffness(
    nodes: &[[f64; 3]; 3],
    thickness: f64,
    material: &IsotropicElastic,
) -> ElementStiffness {
    use crate::elements::mitc3_plus::{Mitc3Plus, TyingShears};
    assert!(
        thickness > 0.0,
        "shell_element_stiffness: thickness must be positive, got {thickness}"
    );
    let section = ShellSection::new(thickness, *material);
    // Element-size constant — avoid hard-coding 18 throughout. (Per-node and
    // node counts now live in the shared assembly helpers.)
    const NDOF: usize = Mitc3Plus::N_DOFS; // 18 total DOFs

    let frame = build_shell_frame(nodes);
    let r = frame.r; // rotation matrix: row i = local basis eᵢ in global coords
    let area = frame.area;
    let t = thickness;

    // Transverse-shear D scalar: κ·G
    let kappa_g = ShellSection::shear_kappa_g(material);

    // Shared kinematics: local 2D coords, shape gradients, B_cov, J2⁻ᵀ, det2.
    let kin = crate::shell_kinematics::shell_kinematics(nodes, &frame);
    let dn = kin.dn;

    // --- 18×18 K_local (assembled in local frame) ---
    let mut k_loc = [[0.0_f64; NDOF]; NDOF];

    // ---- Membrane K ----
    // B_m is 3×9 (rows: ε_xx, ε_yy, γ_xy; per-node 2-col blocks map (u_x, u_y) →
    // local DOFs 6i+{0,1}). Assembled by the shared helper, so it is structurally
    // bit-identical to the MITC3+ membrane block.
    accumulate_membrane_k(&mut k_loc, &dn, &section.membrane_d(), area);

    // ---- Bending K (nodal) ----
    // B_b is 3×9 (rows: κ_xx, κ_yy, 2κ_xy; per-node 2-col blocks map (θ_x, θ_y) →
    // local DOFs 6i+{3,4}). Assembled by the shared helper, so it is structurally
    // bit-identical to the MITC3+ nodal bending block.
    accumulate_bending_k_nodal(&mut k_loc, &dn, &section.bending_d(), area);

    // ---- Transverse-shear K (step 10, implemented here) ----
    // MITC3 assumed-strain interpolation.
    // Physical DOFs per node for shear: u_z (6n+2), θ_x (6n+3), θ_y (6n+4).
    let det2 = kin.det2;
    let inv_t = kin.jac2_inv_t;

    // MITC3 assumed-strain: covariant shear B-matrix from shared kinematics helper.
    // See shell_kinematics::shell_kinematics for the single source of truth.
    let b_cov = kin.b_cov_at_tying_points;
    let tying_pts = Mitc3Plus.tying_points();

    // For each quadrature point (= tying point, weight=1/6, det2 is Jacobian),
    // compute the MITC3 projected B_s_phys (2×18) and accumulate K_s.
    // The MITC3 interpolation is linear: for each DOF column d, the projected
    // covariant strain is interpolate_assumed_shear(sampled_for_column_d, qp).
    // We handle this column-by-column for all 18 DOFs, building B_s_phys[2][18].

    let qp_weight = 1.0 / 6.0; // each of A, B, C has weight 1/6 (sum=1/2=ref-tri area)

    for qp in tying_pts.iter() {
        // Build projected covariant B_s at this quadrature point (2×NDOF).
        let mut b_s_cov_qp = [[0.0_f64; NDOF]; 2];
        for dof in 0..NDOF {
            // For column `dof`, the covariant strain at each tying point is b_cov[tp][comp][dof].
            // TyingShears flat fields: gamma_<comp>_at_<point> = b_cov[tp][component][dof].
            let sampled = TyingShears {
                gamma_xi_zeta_at_a: b_cov[0][0][dof],
                gamma_eta_zeta_at_b: b_cov[1][1][dof],
                gamma_xi_zeta_at_c: b_cov[2][0][dof],
                gamma_eta_zeta_at_c: b_cov[2][1][dof],
            };
            let projected = Mitc3Plus.interpolate_assumed_shear(sampled, qp.coord);
            b_s_cov_qp[0][dof] = projected.gamma_xi_zeta;
            b_s_cov_qp[1][dof] = projected.gamma_eta_zeta;
        }

        // Convert covariant to physical: b_s_phys = J2⁻ᵀ · b_s_cov
        let mut b_s_phys = [[0.0_f64; NDOF]; 2];
        for dof in 0..NDOF {
            b_s_phys[0][dof] = inv_t[0][0] * b_s_cov_qp[0][dof] + inv_t[0][1] * b_s_cov_qp[1][dof];
            b_s_phys[1][dof] = inv_t[1][0] * b_s_cov_qp[0][dof] + inv_t[1][1] * b_s_cov_qp[1][dof];
        }

        // Accumulate K_s += B_sᵀ · (κ·G·t) · B_s · det2 · weight
        let scale = kappa_g * t * det2 * qp_weight;
        for a in 0..NDOF {
            for b in 0..NDOF {
                let v = (b_s_phys[0][a] * b_s_phys[0][b] + b_s_phys[1][a] * b_s_phys[1][b]) * scale;
                k_loc[a][b] += v;
            }
        }
    }

    // ---- Facet-normal drilling stabilization ----
    accumulate_drilling_k(&mut k_loc, &dn, area, t, material);

    // ---- Symmetrize, then rotate local → global (shared helpers) ----
    // Each B^T·D·B contribution is symmetric in form; averaging the triangles
    // minimises residual asymmetry before the Rᵀ·K·R block rotation.
    symmetrize_in_place(&mut k_loc);
    let k_glob = rotate_local_to_global(&k_loc, &r);
    pack_element_stiffness(&k_glob)
}

/// Compute the 18×18 element stiffness for the genuine flat-facet **MITC3+**
/// shell element (Lee, Lee & Bathe 2014), sibling of the bare-MITC3
/// [`shell_element_stiffness`].
///
/// `nodes`, `thickness`, `material`, the DOF ordering, the facet-normal
/// drilling stabilization, and the local→global rotation are all exactly as
/// documented on [`shell_element_stiffness`]; only the transverse-shear
/// treatment differs.
///
/// # Formulation (element-local, flat facet, constant Jacobian)
///
/// The section rotations are enriched by a cubic bubble `f_b = ξη(1−ξ−η)` tied
/// to an internal centroid node, adding 2 internal rotational DOFs
/// `(Δβ_x, Δβ_y)` → a 20×20 *uncondensed* local matrix, statically condensed:
///
/// ```text
/// K* = K_NN − K_NB · K_BB⁻¹ · K_BN        (18×18)
/// ```
///
/// ## The assumed transverse-shear field (esc-3392)
///
/// On a flat, constant-Jacobian facet the cubic bubble is **inert in transverse
/// shear**: the nodal↔bubble shear coupling `K_NB^shear ≡ 0` (the
/// divergence-theorem result of task 3349, re-derived for the flat-facet shear
/// field — DD#2 retracted). The MITC3+ assumed transverse-shear field is
/// therefore **entirely nodal**: the metric-carrying three-node (DISP3)
/// covariant shear ([`crate::shell_kinematics::ShellKinematics::covariant_shear_b`])
/// is sampled at the six *interior* tying points A–F and
/// re-interpolated via the MITC3+ assumed field (Eq. 9,
/// [`Mitc3Plus::interpolate_assumed_shear_mitc3_plus`]). That field differs from
/// bare MITC3's edge-midpoint Eq. 5 by O(1) structural terms, so it is a softer,
/// patch-consistent, rigid-safe field — and `K*` is **not** bit-identical to
/// [`shell_element_stiffness`].
///
/// ## Block contents
///
/// - **K_NN** — the 18 nodal DOFs: membrane + nodal bending (both assembled by
///   the shared [`accumulate_membrane_k`] / [`accumulate_bending_k_nodal`]
///   helpers, so bit-identical to bare MITC3 *by construction*) + the **MITC3+
///   interior-tying assumed-shear** block (the A–F / Eq. 9 field; softer than and
///   distinct from bare MITC3's edge-midpoint block). This is what `K*` reduces
///   to (see K_NB below).
/// - **K_BB** — the bubble bending self-stiffness `∫ ∇f_b·D_b·∇f_b`; SPD, so the
///   2×2 inverse used by the condensation is well-posed.
/// - **K_NB / K_BN** — bubble↔nodal coupling, **identically zero on a flat
///   facet** in *both* bending (`∫_T ∇f_b dA = ∮ f_b·n ds = 0`, divergence
///   theorem) *and* shear (bubble out of the shear field). The static
///   condensation correction `K_NB·K_BB⁻¹·K_BN` is therefore zero and
///   `K* = K_NN` exactly. The 20×20 skeleton + 2×2 condensation are retained for
///   faithfulness to the formulation and as the substrate the curved/director
///   element (task 4068) activates — there `K_NB ≠ 0` and the bubble does work.
///
/// ## Patch-test consistency
///
/// A *constant* transverse-shear state (e.g. uniform `θ_y`, `w = 0`) samples to a
/// constant covariant shear at all six interior points; Eq. 9 reproduces a
/// constant field exactly (`ĉ = 0`), so the nodal assumed-shear block reproduces
/// the constant state and the membrane/bending patch tests are inherited from
/// bare MITC3. Rigid-body modes give identically-zero covariant shear ⇒ the
/// assumed field vanishes ⇒ the 6 rigid null modes are preserved.
#[allow(clippy::needless_range_loop)]
pub fn shell_element_stiffness_mitc3_plus(
    nodes: &[[f64; 3]; 3],
    thickness: f64,
    material: &IsotropicElastic,
) -> ElementStiffness {
    use crate::elements::mitc3_plus::{Mitc3Plus, ShearStrain};
    assert!(
        thickness > 0.0,
        "shell_element_stiffness_mitc3_plus: thickness must be positive, got {thickness}"
    );
    let section = ShellSection::new(thickness, *material);
    const NDOF: usize = Mitc3Plus::N_DOFS; // 18 nodal DOFs
    // (Per-node / node counts and the bubble columns live with the shared helpers.)

    let frame = build_shell_frame(nodes);
    let r = frame.r;
    let area = frame.area;
    let t = thickness;
    let kappa_g = ShellSection::shear_kappa_g(material);

    let kin = crate::shell_kinematics::shell_kinematics(nodes, &frame);
    let dn = kin.dn;
    let det2 = kin.det2;
    let inv_t = kin.jac2_inv_t;

    // --- 20×20 uncondensed local matrix ---
    let mut k = [[0.0_f64; NU_ELEM]; NU_ELEM];

    // ---- Membrane K (nodal only; the bubble does not enter membrane) ----
    // Shared helper → bit-identical to bare MITC3's membrane block by construction.
    accumulate_membrane_k(&mut k, &dn, &section.membrane_d(), area);

    // ---- Bending K ----
    let t3_dpl = section.bending_d();
    // Nodal bending K_NN — shared helper → bit-identical to bare MITC3.
    accumulate_bending_k_nodal(&mut k, &dn, &t3_dpl, area);

    // K_BB is inert here (K_NB ≡ 0); see accumulate_bubble_k_bb / condense_bubble.
    accumulate_bubble_k_bb(&mut k, &inv_t, det2, &t3_dpl);

    // Interior tying points of the MITC3+ assumed transverse-shear field.
    let interior = Mitc3Plus.interior_tying_points();

    // ---- MITC3+ transverse-shear K (Lee, Lee & Bathe 2014, Eq. 9) ----
    // On a flat facet the cubic bubble is INERT in transverse shear
    // (K_NB^shear ≡ 0; DD#2 retracted — esc-3392 corrected resolution). The
    // assumed field is NODAL: sample the metric-carrying three-node (DISP3)
    // covariant transverse shear (`ShellKinematics::covariant_shear_b`) at the
    // six interior tying points A-F and re-interpolate via Eq. 9 — a different
    // field from bare MITC3's edge-midpoint Eq. 5 (the difference has O(1)
    // structural terms, so K* is NOT bit-identical to bare MITC3). The bubble
    // enters BENDING only (K_BB^bend above), so the shear block touches the 18
    // nodal DOFs only and the bubble columns (18, 19) of the shear stay zero ⇒
    // K_NB = 0.
    let mut b_tp = [[[0.0_f64; NDOF]; 2]; Mitc3Plus::N_INTERIOR_TYING_POINTS];
    for (kk, tp) in interior.iter().enumerate() {
        b_tp[kk] = kin.covariant_shear_b(tp.coord);
    }

    // The assumed covariant field (Eq. 9) is linear in (r,s), so the shear
    // energy integrand is quadratic; the symmetric 3-point rule at the interior
    // A, B, C orbit (= interior[0..3], each weight 1/6) integrates it exactly.
    let quad_pts = [interior[0].coord, interior[1].coord, interior[2].coord];
    let qp_weight = 1.0 / 6.0;
    for qp in quad_pts {
        // Assumed covariant shear B (2 × NDOF) at qp, column by column via Eq. 9.
        let mut b_cov_qp = [[0.0_f64; NDOF]; 2];
        for dof in 0..NDOF {
            let samples: [ShearStrain; Mitc3Plus::N_INTERIOR_TYING_POINTS] = [
                ShearStrain { gamma_xi_zeta: b_tp[0][0][dof], gamma_eta_zeta: b_tp[0][1][dof] },
                ShearStrain { gamma_xi_zeta: b_tp[1][0][dof], gamma_eta_zeta: b_tp[1][1][dof] },
                ShearStrain { gamma_xi_zeta: b_tp[2][0][dof], gamma_eta_zeta: b_tp[2][1][dof] },
                ShearStrain { gamma_xi_zeta: b_tp[3][0][dof], gamma_eta_zeta: b_tp[3][1][dof] },
                ShearStrain { gamma_xi_zeta: b_tp[4][0][dof], gamma_eta_zeta: b_tp[4][1][dof] },
                ShearStrain { gamma_xi_zeta: b_tp[5][0][dof], gamma_eta_zeta: b_tp[5][1][dof] },
            ];
            let proj = Mitc3Plus.interpolate_assumed_shear_mitc3_plus(&samples, qp);
            b_cov_qp[0][dof] = proj.gamma_xi_zeta;
            b_cov_qp[1][dof] = proj.gamma_eta_zeta;
        }
        // covariant → physical via J2⁻ᵀ
        let mut b_phys = [[0.0_f64; NDOF]; 2];
        for dof in 0..NDOF {
            b_phys[0][dof] = inv_t[0][0] * b_cov_qp[0][dof] + inv_t[0][1] * b_cov_qp[1][dof];
            b_phys[1][dof] = inv_t[1][0] * b_cov_qp[0][dof] + inv_t[1][1] * b_cov_qp[1][dof];
        }
        let scale = kappa_g * t * det2 * qp_weight;
        for a in 0..NDOF {
            for b in 0..NDOF {
                k[a][b] += (b_phys[0][a] * b_phys[0][b] + b_phys[1][a] * b_phys[1][b]) * scale;
            }
        }
    }

    // ---- Static condensation of the 2 bubble DOFs ----
    // K* = K_NN − K_NB · K_BB⁻¹ · K_BN, closed-form 2×2 inverse of K_BB.
    //
    // PROVABLY A NO-OP ON A FLAT FACET: the bubble↔nodal coupling K_NB is never
    // assembled — membrane/bending touch only nodal DOFs, the bubble bending
    // self-term writes only the (BX,BY) block, and the bubble is inert in shear
    // (K_NB^shear ≡ 0; DD#2 retracted). So K_NB ≡ 0 (bit-zero), the correction
    // K_NB·K_BB⁻¹·K_BN is identically zero, and K* = K_NN exactly. The full 2×2
    // condensation is retained as faithful scaffolding for task 4068, where the
    // curved/director substrate makes K_NB ≠ 0 and the bubble does work.
    debug_assert!(
        bubble_coupling_is_bit_zero(&k),
        "MITC3+ flat-facet invariant: K_NB/K_BN must be bit-zero so condensation is a no-op (K* = K_NN)"
    );
    let mut k_loc = condense_bubble(&k);

    // ---- Facet-normal drilling stabilization ----
    // It touches no bubble DOF, so adding it after condensation equals adding
    // it before.
    accumulate_drilling_k(&mut k_loc, &dn, area, t, material);

    // ---- Symmetrize, then rotate local → global (shared helpers, identical to
    // the bare path — only the transverse-shear treatment differs) ----
    symmetrize_in_place(&mut k_loc);
    let k_glob = rotate_local_to_global(&k_loc, &r);
    pack_element_stiffness(&k_glob)
}

/// Which membrane strain–displacement operator the degenerate shell integrates.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MembraneStrain {
    Displacement,
    Assumed,
}

/// Whether the cubic rotation bubble couples to the nodal DOFs on a curved element.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RotationBubble {
    Off,
    On,
}

/// The degenerate shell's two independent formulation choices.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct DegenerateFormulation {
    membrane: MembraneStrain,
    bubble: RotationBubble,
}

/// Compute the 18×18 element stiffness for the **degenerated (continuum-based)
/// shell** element (task 4068): per-node directors + a varying element Jacobian,
/// carrying the MITC3+ assumed transverse-shear field (task 3392).
///
/// `nodes` are the three mid-surface vertex positions (global coords),
/// `directors` the per-node unit directors `V_i` (provenance-agnostic — supplied
/// explicitly by the caller; see [`crate::elements::degenerate_shell`] for the
/// neighbour-averaged fallback), `thicknesses` the per-node thicknesses `t_i`,
/// and `material` the isotropic linear-elastic law. DOF ordering and the
/// [`ElementStiffness`] container are exactly as documented on
/// [`shell_element_stiffness`].
///
/// The degenerate strains read a nodal rotation only through `θᵢ × Vᵢ`, so the
/// rotation about each director has no stiffness of its own. The element adds
/// the same facet-normal drilling stabilization as the flat siblings
/// (`crate::elements::shell_drilling`), built in the chord-facet frame at the
/// mean nodal thickness and rotated into the global frame; on a flat facet it
/// is therefore identical to flat MITC3+'s.
///
/// # Formulation (Ahmad/Bathe degenerated shell)
///
/// The element integrates `K = ∫_V Bᵀ D B dV` directly over the reference
/// triangle × `[-1, 1]`:
///
/// ```text
/// K = Σ_qp  w_inplane · w_ζ · ( B_mbᵀ D_pl B_mb  +  B_sᵀ (κG) B_s ) · det(J)
/// ```
///
/// - **B_mb** (3×18) — the membrane+bending strain–displacement operator from
///   the director-fibre displacement field pushed through `J⁻¹`
///   ([`crate::elements::degenerate_shell::degenerate_membrane_bending_b`]). The
///   through-thickness `ζ`-dependence makes a single operator carry *both*
///   membrane (ζ⁰) and bending (ζ²) — no separate `t` / `t³/12` split.
/// - **B_s** (2×18) — the carried MITC3+ interior-tying assumed transverse-shear
///   field, covariant→physical-mapped against the **varying** `J`
///   ([`crate::elements::degenerate_shell::degenerate_transverse_shear_b`]).
/// - **D_pl** (3×3) — the per-point local-lamina plane-stress law
///   ([`plane_stress_d`]); both B-matrices express strain in the same per-point
///   lamina frame, so the constitutive law applies without a separate rotation.
///
/// Because both B-matrices map **global** DOFs to lamina-frame strains, `K` is
/// assembled directly in the global frame — there is no `Rᵀ·K·R` step (unlike the
/// flat-facet siblings, which build `K` in a local frame first).
///
/// ## Quadrature
///
/// - In-plane: the symmetric 3-point interior-tying orbit (`interior[0..3]`,
///   weight `1/6` each) — the same rule [`shell_element_stiffness_mitc3_plus`]
///   uses for its shear, so it integrates the quadratic assumed-shear energy
///   exactly and reduces to the flat MITC3+ shear quadrature when flat.
/// - Through-thickness: 2-point Gauss in `ζ` (nodes `±1/√3`, weight `1`), exact
///   for the degree-≤2 `ζ`-integrand of a linear-director shell. (On a flat facet
///   `J` is `ζ`-invariant and this reproduces the closed-form `t` / `t³/12`
///   thickness integrals exactly — the flat-reduction anchor.)
///
/// # Retained MITC3+ skeleton
///
/// The 20×20 uncondensed skeleton + 2×2 bubble static condensation of
/// [`shell_element_stiffness_mitc3_plus`] is retained: the nodal block `K_NN` is
/// the degenerate integral above, the bubble bending self-term `K_BB` is carried
/// for a well-posed (SPD) condensation, and the nodal↔bubble coupling `K_NB` is
/// **zero** here (the carried nodal B-matrices do not write the bubble columns —
/// activating the bubble on the director substrate is task 4065's ANS-membrane).
/// So the closed-form condensation is a no-op and `K* = K_NN`, structurally
/// identical to the flat MITC3+ path.
///
/// # Shared core over two orthogonal formulation axes
///
/// `formulation.membrane` selects the membrane strain–displacement operator:
/// [`MembraneStrain::Displacement`] is the displacement-based membrane (the task
/// 4068 substrate, exposed verbatim as [`shell_element_stiffness_degenerate`]);
/// [`MembraneStrain::Assumed`] swaps ONLY the membrane (`ζ=0`) part of `B_mb` for
/// the assumed-natural-strain membrane field
/// ([`shell_element_stiffness_degenerate_ans`], task 4069).
///
/// `formulation.bubble` = [`RotationBubble::On`] activates the nodal↔bubble
/// coupling K_NB/K_BN on **curved** (non-parallel-director) elements (task
/// 4065). When all three directors are parallel (flat facet), the function
/// short-circuits and leaves K_NB bit-zero (flat-inertness), so existing flat
/// benchmarks are unaffected. On a curved element, `degenerate_bubble_bending_b`
/// contributes a non-zero K_NB, and the closed-form Schur condensation
/// `K* = K_NN − K_NB·K_BB⁻¹·K_BN` then does real work (K* ≼ K_NN strictly).
#[allow(clippy::needless_range_loop)]
fn degenerate_stiffness_core(
    nodes: &[[f64; 3]; 3],
    directors: &[crate::elements::degenerate_shell::Director; 3],
    thicknesses: &[f64; 3],
    material: &IsotropicElastic,
    formulation: DegenerateFormulation,
) -> ElementStiffness {
    use crate::elements::degenerate_shell::{
        ShellRefCoord3, degenerate_assumed_membrane_b, degenerate_bubble_bending_b,
        degenerate_jacobian, degenerate_membrane_bending_b, degenerate_transverse_shear_b,
    };
    use crate::elements::mitc3_plus::Mitc3Plus;

    for (i, &t) in thicknesses.iter().enumerate() {
        assert!(
            t > 0.0,
            "shell_element_stiffness_degenerate: thickness[{i}] must be positive, got {t}"
        );
    }
    const NDOF: usize = Mitc3Plus::N_DOFS; // 18 nodal DOFs

    let d_pl = plane_stress_d(material);
    let kappa_g = ShellSection::shear_kappa_g(material);

    // Parallel-director short-circuit for the rotation bubble: on a flat facet
    // (all directors parallel) K_NB integrates to zero and the bubble is inert.
    // Detecting parallel directors with |V₀ × Vᵢ|² < 1e-28 (unit vectors:
    // |cross|² = sin²θ < 1e-28 iff θ < 1e-14 rad) guarantees bit-exact K_NB=0
    // on every flat benchmark without relying on numerical cancellation.
    let bubble_active = formulation.bubble == RotationBubble::On && {
        let v0 = directors[0];
        !directors[1..].iter().all(|v| {
            let cx = v0[1] * v[2] - v0[2] * v[1];
            let cy = v0[2] * v[0] - v0[0] * v[2];
            let cz = v0[0] * v[1] - v0[1] * v[0];
            cx * cx + cy * cy + cz * cz < 1e-28
        }) // non-parallel ⇒ curved ⇒ activate bubble
    };

    // --- 20×20 uncondensed local matrix (nodal 18 + 2 bubble) ---
    let mut k = [[0.0_f64; NU_ELEM]; NU_ELEM];

    // ---- Nodal K_NN: numerically integrate membrane+bending + transverse shear
    // over the reference triangle × [-1, 1]. In-plane: the 3-point interior-tying
    // orbit (weight 1/6); through-thickness: 2-point Gauss in ζ (±1/√3, weight 1).
    let interior = Mitc3Plus.interior_tying_points();
    let inplane = [interior[0].coord, interior[1].coord, interior[2].coord];
    let w_inplane = 1.0 / 6.0;
    let zeta_node = 1.0 / 3.0_f64.sqrt();
    let zeta_gauss = [-zeta_node, zeta_node];
    let w_zeta = 1.0_f64;

    for ip in inplane.iter() {
        // For the ANS variant, the membrane reference (displacement membrane at
        // ζ=0) and the ANS membrane field depend ONLY on the in-plane point — not
        // on the through-thickness Gauss point ζ — so hoist them out of the ζ loop
        // and evaluate them once per `ip`. degenerate_assumed_membrane_b is the
        // expensive term (a covariant tying-point evaluation + a Jacobian inverse +
        // lamina frame), and the ζ loop runs twice, so this halves the per-`ip` ANS
        // overhead. The non-ANS path never evaluates these (no extra cost).
        let (b_mem_ans, b_mem_disp) = match formulation.membrane {
            MembraneStrain::Assumed => {
                let mid = ShellRefCoord3::new(ip.xi, ip.eta, 0.0);
                (
                    degenerate_assumed_membrane_b(nodes, directors, thicknesses, mid),
                    degenerate_membrane_bending_b(nodes, directors, thicknesses, mid),
                )
            }
            MembraneStrain::Displacement => ([[0.0_f64; NDOF]; 3], [[0.0_f64; NDOF]; 3]),
        };
        for &zeta in zeta_gauss.iter() {
            let c3 = ShellRefCoord3::new(ip.xi, ip.eta, zeta);
            // jm is reused by degenerate_bubble_bending_b on the bubble-active path
            // to avoid a redundant Jacobian evaluation.
            let (jm, det) = degenerate_jacobian(nodes, directors, thicknesses, c3);
            let b_mb = match formulation.membrane {
                MembraneStrain::Assumed => {
                    // ANS membrane + displacement bending remainder: swap ONLY the
                    // membrane (ζ=0) part of B_mb for the assumed-natural-strain
                    // field, keeping the displacement bending and transverse shear
                    // exactly as the 4068 substrate built them:
                    //   B_ans(ζ) = B_mem_ANS + B_full(ζ) − B_mem_disp(ζ=0)
                    // On a flat facet B_mem_ANS = B_mem_disp(ζ=0), so B_ans = B_full
                    // (zero change to the flat element). B_mem_ANS and B_mem_disp are
                    // ζ-independent (hoisted above); only B_full(ζ) varies with ζ.
                    let b_full = degenerate_membrane_bending_b(nodes, directors, thicknesses, c3);
                    let mut b = [[0.0_f64; NDOF]; 3];
                    for r in 0..3 {
                        for col in 0..NDOF {
                            b[r][col] = b_mem_ans[r][col] + b_full[r][col] - b_mem_disp[r][col];
                        }
                    }
                    b
                }
                MembraneStrain::Displacement => {
                    degenerate_membrane_bending_b(nodes, directors, thicknesses, c3)
                }
            };
            let b_s = degenerate_transverse_shear_b(nodes, directors, thicknesses, c3);
            // The physical volume element is dV = |det J| dξ dη dζ, so the
            // integration measure must be |det|.  Using the signed det negates
            // the entire BᵀDB contribution when per-node directors oppose the
            // in-plane mesh winding (det(J) = (g_ξ×g_η)·g_ζ < 0), flipping K
            // to negative-definite (task 4068 bug; hemisphere sign-reversal).
            // |det| makes the element PSD and orientation-robust — invariant to
            // a global director sign flip and to mesh winding direction.
            // Where det>0 already (all flat-facet unit tests, pinched-cylinder /
            // ANS-cylinder benchmarks), det.abs() is a bitwise no-op.
            let scale = w_inplane * w_zeta * det.abs();

            // D_pl · B_mb (3×18), reused across the symmetric outer product.
            let mut db = [[0.0_f64; NDOF]; 3];
            for r in 0..3 {
                for col in 0..NDOF {
                    db[r][col] = d_pl[r][0] * b_mb[0][col]
                        + d_pl[r][1] * b_mb[1][col]
                        + d_pl[r][2] * b_mb[2][col];
                }
            }
            for a in 0..NDOF {
                for b in 0..NDOF {
                    // membrane+bending: B_mbᵀ · (D_pl · B_mb)
                    let mut v = b_mb[0][a] * db[0][b]
                        + b_mb[1][a] * db[1][b]
                        + b_mb[2][a] * db[2][b];
                    // transverse shear: B_sᵀ · (κG·I₂) · B_s
                    v += kappa_g * (b_s[0][a] * b_s[0][b] + b_s[1][a] * b_s[1][b]);
                    k[a][b] += v * scale;
                }
            }

            // ---- Nodal↔bubble coupling K_NB / K_BN + bubble self-stiffness K_BB ----
            // Active only on curved (non-parallel-director) elements.  On flat
            // patches the short-circuit above sets bubble_active=false, so K_NB
            // stays bit-zero and the condensation remains a no-op (K* = K_NN).
            //
            // K_BB is also accumulated here (on the curved path) using the SAME
            // degenerate (curved) Jacobian so that the full 20×20 block
            // [K_NN K_NB; K_BN K_BB] is a proper B^T·D·B form and the Schur
            // complement K* = K_NN − K_NB·K_BB⁻¹·K_BN is guaranteed PSD.
            // Using the flat K_BB (below) on a curved element breaks this
            // guarantee and can produce indefinite K* after assembly.
            if bubble_active {
                // Bubble bending B (3×2): Δβ_x (col 0) and Δβ_y (col 1).
                // Pass the already-computed Jacobian jm to avoid re-evaluating it.
                let b_bub = degenerate_bubble_bending_b(&jm, directors, thicknesses, c3);
                // D_pl · B_bubble (3×2).
                let mut db_bub = [[0.0_f64; 2]; 3];
                for r in 0..3 {
                    for cc in 0..2 {
                        db_bub[r][cc] = d_pl[r][0] * b_bub[0][cc]
                            + d_pl[r][1] * b_bub[1][cc]
                            + d_pl[r][2] * b_bub[2][cc];
                    }
                }
                // Accumulate K_NB[a][BX/BY] and K_BN[BX/BY][a] = K_NB^T.
                for a in 0..NDOF {
                    let nb_x = b_mb[0][a] * db_bub[0][0]
                        + b_mb[1][a] * db_bub[1][0]
                        + b_mb[2][a] * db_bub[2][0];
                    let nb_y = b_mb[0][a] * db_bub[0][1]
                        + b_mb[1][a] * db_bub[1][1]
                        + b_mb[2][a] * db_bub[2][1];
                    k[a][BX] += nb_x * scale;
                    k[BX][a] += nb_x * scale; // K_BN = K_NB^T (symmetric)
                    k[a][BY] += nb_y * scale;
                    k[BY][a] += nb_y * scale;
                }
                // K_BB (bubble self-stiffness, curved kinematics — consistent with K_NB).
                // B_bub^T · D_pl · B_bub, same quadrature point and scale as K_NB.
                for a in 0..2 {
                    let ca = if a == 0 { BX } else { BY };
                    for b in 0..2 {
                        let cb = if b == 0 { BX } else { BY };
                        let v = b_bub[0][a] * db_bub[0][b]
                            + b_bub[1][a] * db_bub[1][b]
                            + b_bub[2][a] * db_bub[2][b];
                        k[ca][cb] += v * scale;
                    }
                }
            }
        }
    }

    // The chord facet and the mean nodal thickness: the flat surrogate used by
    // the inert-path K_BB below and by the drilling stabilization.
    let t_avg = (thicknesses[0] + thicknesses[1] + thicknesses[2]) / 3.0;
    let frame = build_shell_frame(nodes);
    let kin = crate::shell_kinematics::shell_kinematics(nodes, &frame);

    // ---- Bubble bending self-term K_BB (flat mid-surface kinematics, inert path) ----
    // The bubble-active (curved) path accumulated its K_BB from the degenerate
    // kinematics in the quadrature loop above. The inert path takes the MITC3+
    // flat-facet K_BB instead, at a constant-thickness surrogate section of the
    // mean nodal thickness; K_NB ≡ 0 there, so K_BB is inert (see
    // accumulate_bubble_k_bb / condense_bubble).
    if !bubble_active {
        let flat_surrogate = ShellSection::new(t_avg, *material);
        accumulate_bubble_k_bb(
            &mut k,
            &kin.jac2_inv_t,
            kin.det2,
            &flat_surrogate.bending_d(),
        );
    }

    // ---- Static condensation of the 2 bubble DOFs ----
    // K* = K_NN − K_NB · K_BB⁻¹ · K_BN.
    // When bubble_active=false (flat facet or bubble disabled): K_NB/K_BN are
    // bit-zero (the coupling block was never written), so the correction vanishes
    // and K* = K_NN exactly.  The debug_assert below enforces this invariant on
    // the inert path.
    // When bubble_active=true (curved element with RotationBubble::On): K_NB ≠ 0
    // and the condensation does real work (K* ≼ K_NN by the Schur/Loewner argument).
    // K_BB is structurally SPD there — a Gram matrix B_bubᵀ·D·B_bub assembled from
    // the same degenerate kinematics as K_NB — so `condense_bubble`'s near-singular
    // guard only falls back for a nearly-flat element that narrowly passed the
    // parallel-director threshold.
    debug_assert!(
        bubble_active || bubble_coupling_is_bit_zero(&k),
        "degenerate flat-skeleton invariant: K_NB/K_BN must be bit-zero on the inert/flat path (K* = K_NN)"
    );
    let mut k_loc = condense_bubble(&k);

    // ---- Facet-normal drilling stabilization ----
    // Built in the chord-facet frame (the flat siblings' frame, so a flat facet
    // gets the identical block), then rotated into the global frame K lives in.
    let mut drilling = [[0.0_f64; NDOF]; NDOF];
    accumulate_drilling_k(&mut drilling, &kin.dn, frame.area, t_avg, material);
    let drilling = rotate_local_to_global(&drilling, &frame.r);
    for (k_row, drilling_row) in k_loc.iter_mut().zip(drilling.iter()) {
        for (k_ab, d_ab) in k_row.iter_mut().zip(drilling_row.iter()) {
            *k_ab += d_ab;
        }
    }

    // ---- Symmetrize and pack ----
    // The degenerate B-matrices map global DOFs to lamina-frame strains, so K is
    // already in the global frame — there is NO local→global rotation of K itself
    // (unlike the flat-facet siblings). Each Bᵀ·D·B contribution is symmetric in
    // form; averaging the triangles minimises residual asymmetry before packing.
    symmetrize_in_place(&mut k_loc);
    pack_element_stiffness(&k_loc)
}

/// Degenerated (continuum-based) shell element stiffness with the
/// **displacement-based** membrane operator — the task 4068 substrate. Thin
/// wrapper over [`degenerate_stiffness_core`] with the assumed-membrane field
/// DISABLED, so the element is behaviourally identical to the original 4068
/// formulation and its patch / rigid-body / symmetry tests keep guarding the
/// substrate unchanged. See the core's docs for the full formulation.
// G-allow: degenerate-shell element-stiffness entry point, task #4068 (displacement-based substrate, done); reached on the shell-routing compute path via fn-pointer registration the orphan audit cannot trace; guarded by degenerate-stiffness patch/rigid-body/symmetry tests.
pub fn shell_element_stiffness_degenerate(
    nodes: &[[f64; 3]; 3],
    directors: &[crate::elements::degenerate_shell::Director; 3],
    thicknesses: &[f64; 3],
    material: &IsotropicElastic,
) -> ElementStiffness {
    degenerate_stiffness_core(
        nodes,
        directors,
        thicknesses,
        material,
        DegenerateFormulation {
            membrane: MembraneStrain::Displacement,
            bubble: RotationBubble::Off,
        },
    )
}

/// Degenerated shell element stiffness with the assumed-natural-strain
/// **membrane** field active — the task 4069 membrane-locking cure. Identical to
/// [`shell_element_stiffness_degenerate`] except the membrane part of `B_mb` is
/// replaced by
/// [`degenerate_assumed_membrane_b`](crate::elements::degenerate_shell::degenerate_assumed_membrane_b)
/// (ANS membrane + displacement bending remainder); the transverse shear, the
/// cubic bubble (`K_NB ≡ 0`), and the quadrature are unchanged. The ANS membrane
/// filters the curvature-induced parasitic membrane energy the displacement field
/// carries on a curved (tilted-director) element, softening the over-stiff
/// response toward the reference. On a flat facet it reduces exactly to
/// [`shell_element_stiffness_degenerate`].
// G-allow: degenerate-shell element-stiffness entry point, task #4069 (ANS membrane variant of #4068, done); reached on the shell-routing compute path via fn-pointer registration the orphan audit cannot trace; guarded by degenerate-stiffness acceptance tests.
pub fn shell_element_stiffness_degenerate_ans(
    nodes: &[[f64; 3]; 3],
    directors: &[crate::elements::degenerate_shell::Director; 3],
    thicknesses: &[f64; 3],
    material: &IsotropicElastic,
) -> ElementStiffness {
    degenerate_stiffness_core(
        nodes,
        directors,
        thicknesses,
        material,
        DegenerateFormulation {
            membrane: MembraneStrain::Assumed,
            bubble: RotationBubble::Off,
        },
    )
}

/// Degenerated shell element stiffness with the assumed-natural-strain **membrane**
/// field (task 4069) **and** the active rotation-bubble K_NB coupling (task 4065).
///
/// On a **flat facet** (all directors parallel) the bubble coupling integrates to
/// zero (parallel-director short-circuit), so this entry point is behaviourally
/// identical to [`shell_element_stiffness_degenerate_ans`] — no regression risk.
///
/// On a **curved element** (non-parallel directors, varying Jacobian) the cubic
/// bubble `f_b = 27ξη(1−ξ−η)` contributes non-zero columns Δβ_x / Δβ_y to the
/// degenerate membrane+bending strain via
/// [`degenerate_bubble_bending_b`](crate::elements::degenerate_shell::degenerate_bubble_bending_b).
/// These populate K_NB/K_BN, and the Schur condensation
/// `K* = K_NN − K_NB·K_BB⁻¹·K_BN` strictly softens the assembled stiffness
/// (K* ≼ K_NN, Loewner order), moving the normalized displacement ratio toward 1.0
/// for the MacNeal-Harder pinched-cylinder and hemisphere benchmarks.
// G-allow: degenerate-shell element-stiffness entry point, task #4065 (ANS membrane + rotation bubble, done); reached on the shell-routing compute path via fn-pointer registration the orphan audit cannot trace; guarded by bubble coupling and benchmark tests.
pub fn shell_element_stiffness_degenerate_ans_bubble(
    nodes: &[[f64; 3]; 3],
    directors: &[crate::elements::degenerate_shell::Director; 3],
    thicknesses: &[f64; 3],
    material: &IsotropicElastic,
) -> ElementStiffness {
    degenerate_stiffness_core(
        nodes,
        directors,
        thicknesses,
        material,
        DegenerateFormulation {
            membrane: MembraneStrain::Assumed,
            bubble: RotationBubble::On,
        },
    )
}

#[cfg(test)]
#[allow(clippy::needless_range_loop)]
#[allow(clippy::identity_op)] // explicit `ndp * node + dof` form mirrors the DOF layout
mod tests {
    use super::*;
    use crate::constitutive::IsotropicElastic;
    use crate::elements::mitc3_plus::Mitc3Plus;
    use crate::elements::shell_frame::test_support::tilted_q_for_shell_tests;

    fn steel_like() -> IsotropicElastic {
        IsotropicElastic {
            youngs_modulus: 200.0e9,
            poisson_ratio: 0.3,
        }
    }

    const UNIT_TRI: [[f64; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

    /// Compute K · u for an 18-DOF stiffness matrix.
    fn matvec(k: &ElementStiffness, u: &[f64; Mitc3Plus::N_DOFS]) -> [f64; Mitc3Plus::N_DOFS] {
        let mut out = [0.0_f64; Mitc3Plus::N_DOFS];
        for i in 0..Mitc3Plus::N_DOFS {
            for j in 0..Mitc3Plus::N_DOFS {
                out[i] += k.get(i, j) * u[j];
            }
        }
        out
    }

    /// L∞ norm of a fixed-size slice.
    fn linf(v: &[f64]) -> f64 {
        v.iter().fold(0.0_f64, |acc, x| acc.max(x.abs()))
    }

    #[test]
    fn shell_element_stiffness_returns_18_by_18_for_unit_triangle() {
        let k = shell_element_stiffness(&UNIT_TRI, 0.05, &steel_like());
        assert_eq!(k.n_dofs, Mitc3Plus::N_DOFS);
        assert_eq!(k.data.len(), Mitc3Plus::N_DOFS * Mitc3Plus::N_DOFS);
    }

    // --- Membrane patch test (step 7) ---

    #[test]
    fn shell_membrane_patch_test_uniform_in_plane_strain_matches_analytical_energy() {
        // Triangle in xy-plane. Linear u_x = a·x, u_y = b·y, all other DOFs zero.
        // Membrane strain: ε_xx=a, ε_yy=b, γ_xy=0. Area A=0.5.
        // U_analytical = 0.5 · [a, b, 0] · D_pl · [a, b, 0]ᵀ · t · A
        let mat = steel_like();
        let t = 0.05_f64;
        let a = 0.01_f64;
        let b = -0.005_f64;
        let nodes = UNIT_TRI; // p0=(0,0,0), p1=(1,0,0), p2=(0,1,0)
        let k = shell_element_stiffness(&nodes, t, &mat);

        // Build 18-DOF displacement vector: DOF layout NDP·node + i
        // u_x at node i => DOF NDP·i+0; u_y at node i => DOF NDP·i+1
        const NDP: usize = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        // node 0: x=0,y=0 → u_x=0, u_y=0
        // node 1: x=1,y=0 → u_x=a, u_y=0
        u[NDP * 1 + 0] = a * 1.0;
        // node 2: x=0,y=1 → u_x=0, u_y=b
        u[NDP * 2 + 1] = b * 1.0;

        let ku = matvec(&k, &u);
        let u_k: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();

        let d = plane_stress_d(&mat);
        let eps = [a, b, 0.0_f64];
        let d_eps: [f64; 3] = [
            d[0][0] * eps[0] + d[0][1] * eps[1],
            d[1][0] * eps[0] + d[1][1] * eps[1],
            0.0,
        ];
        let area = 0.5_f64;
        let u_analytical = 0.5 * (eps[0] * d_eps[0] + eps[1] * d_eps[1]) * t * area;

        let scale = u_analytical.abs().max(1.0);
        assert!(
            (u_k - u_analytical).abs() < 1e-9 * scale,
            "U_K={u_k}, U_analytical={u_analytical}, rel_err={}",
            (u_k - u_analytical).abs() / scale,
        );
    }

    // --- Symmetry test (step 13) ---

    #[test]
    fn shell_element_stiffness_is_symmetric_within_fp_tolerance() {
        let k = shell_element_stiffness(&UNIT_TRI, 0.05, &steel_like());
        for i in 0..18 {
            for j in 0..18 {
                let kij = k.get(i, j);
                let kji = k.get(j, i);
                let scale = kij.abs().max(kji.abs()).max(1.0);
                assert!(
                    (kij - kji).abs() < 1e-9 * scale,
                    "asymmetry at ({i},{j}): K[i][j]={kij}, K[j][i]={kji}",
                );
            }
        }
    }

    // --- Rigid-body translation null-space (step 15) ---

    #[test]
    fn shell_has_rigid_body_translation_null_space() {
        let k = shell_element_stiffness(&UNIT_TRI, 0.05, &steel_like());
        // Tolerance relative to the maximum absolute K entry: floating-point
        // cancellation in the partition-of-unity sum scales with K_max, so an
        // absolute 1e-9 is too strict when E=200 GPa (K entries ~5e9).  Use
        // the same relative-scale pattern as the rotation null-space test.
        let k_max = k.data.iter().copied().fold(0.0_f64, |a, x| a.max(x.abs()));
        let tol = 1e-9 * k_max.max(1.0);
        for axis in 0..3 {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                u[Mitc3Plus::N_DOFS_PER_NODE * node + axis] = 1.0;
            }
            let ku = matvec(&k, &u);
            assert!(
                linf(&ku) < tol,
                "axis {axis}: linf(K·u_translation) = {}, tol = {tol}",
                linf(&ku),
            );
        }
    }

    // --- Rigid-body rotation null-space (step 17) ---

    #[test]
    fn shell_has_rigid_body_rotation_null_space() {
        // Centroid of unit triangle
        let c = [1.0 / 3.0_f64, 1.0 / 3.0, 0.0_f64];
        let nodes = UNIT_TRI;
        let k = shell_element_stiffness(&nodes, 0.05, &steel_like());

        // For each axis ω ∈ {e_x, e_y, e_z}, build 18-DOF rigid rotation mode.
        // Displacement: u_i = ω × (x_i - c); rotation: θ_i = ω.
        let omega = [[1.0_f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        for &w in &omega {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                let dx = [
                    nodes[node][0] - c[0],
                    nodes[node][1] - c[1],
                    nodes[node][2] - c[2],
                ];
                // u_i = ω × dx
                let ux = w[1] * dx[2] - w[2] * dx[1];
                let uy = w[2] * dx[0] - w[0] * dx[2];
                let uz = w[0] * dx[1] - w[1] * dx[0];
                let ndp = Mitc3Plus::N_DOFS_PER_NODE;
                u[ndp * node + 0] = ux;
                u[ndp * node + 1] = uy;
                u[ndp * node + 2] = uz;
                // θ_i = ω
                u[ndp * node + 3] = w[0];
                u[ndp * node + 4] = w[1];
                u[ndp * node + 5] = w[2];
            }
            let ku = matvec(&k, &u);
            let norm_ku = linf(&ku);
            // Tolerance relative to max absolute entry of K × |u| components
            let ku_scale = k.data.iter().copied().fold(0.0_f64, |a, x| a.max(x.abs()));
            let tol = 1e-9 * ku_scale.max(1.0);
            assert!(
                norm_ku < tol,
                "ω={w:?}: linf(K·u_rotation) = {norm_ku}, tol = {tol}",
            );
        }
    }

    // ====================================================================
    // MITC3+ element (Lee, Lee & Bathe 2014): genuine flat-facet shell with
    // a rotation-bubble + interior-tying assumed transverse-shear field and
    // static condensation of the 2 internal bubble DOFs. Implemented as a
    // sibling of the bare-MITC3 `shell_element_stiffness` above so the bare
    // path stays available as the comparison baseline (see plan task 3392).
    // ====================================================================

    // --- MITC3+ shape + rigid-body null space (task 3392 step-7) ---

    #[test]
    fn mitc3_plus_stiffness_is_18x18_symmetric_finite_with_rigid_body_null_space() {
        let mat = steel_like();
        let t = 0.05_f64;
        let k = shell_element_stiffness_mitc3_plus(&UNIT_TRI, t, &mat);

        // Shape: after static condensation of the 2 bubble DOFs the element
        // matrix is the standard 18×18 (324 entries), same size as bare MITC3.
        assert_eq!(
            k.n_dofs,
            Mitc3Plus::N_DOFS,
            "MITC3+ must condense to N_DOFS = 18"
        );
        assert_eq!(
            k.data.len(),
            Mitc3Plus::N_DOFS * Mitc3Plus::N_DOFS,
            "MITC3+ data length must be 18×18 = 324"
        );

        // Symmetric within fp tolerance and entrywise finite.
        for i in 0..Mitc3Plus::N_DOFS {
            for j in 0..Mitc3Plus::N_DOFS {
                let kij = k.get(i, j);
                let kji = k.get(j, i);
                assert!(kij.is_finite(), "MITC3+ K[{i}][{j}] = {kij} is not finite");
                let scale = kij.abs().max(kji.abs()).max(1.0);
                assert!(
                    (kij - kji).abs() < 1e-9 * scale,
                    "MITC3+ asymmetry at ({i},{j}): {kij} vs {kji}",
                );
            }
        }

        // Rigid-body null space: the 3 rigid translations and 3 rigid rotations
        // must annihilate K (within a k_max-relative tolerance). Static
        // condensation preserves these modes because rigid modes are strain-free
        // (K·u_rigid = 0 in every block, including K_BN). Mirrors the bare-MITC3
        // null-space tests above.
        let k_max = k.data.iter().copied().fold(0.0_f64, |a, x| a.max(x.abs()));
        let tol = 1e-9 * k_max.max(1.0);

        // (a) Rigid translations along each global axis.
        for axis in 0..3 {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                u[Mitc3Plus::N_DOFS_PER_NODE * node + axis] = 1.0;
            }
            let ku = matvec(&k, &u);
            assert!(
                linf(&ku) < tol,
                "MITC3+ translation axis {axis}: linf(K·u) = {}, tol = {tol}",
                linf(&ku),
            );
        }

        // (b) Rigid rotations about the centroid: u_i = ω × (x_i − c), θ_i = ω.
        let c = [1.0 / 3.0_f64, 1.0 / 3.0, 0.0_f64];
        let omega = [[1.0_f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        for &w in &omega {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                let dx = [
                    UNIT_TRI[node][0] - c[0],
                    UNIT_TRI[node][1] - c[1],
                    UNIT_TRI[node][2] - c[2],
                ];
                let ndp = Mitc3Plus::N_DOFS_PER_NODE;
                u[ndp * node + 0] = w[1] * dx[2] - w[2] * dx[1];
                u[ndp * node + 1] = w[2] * dx[0] - w[0] * dx[2];
                u[ndp * node + 2] = w[0] * dx[1] - w[1] * dx[0];
                u[ndp * node + 3] = w[0];
                u[ndp * node + 4] = w[1];
                u[ndp * node + 5] = w[2];
            }
            let ku = matvec(&k, &u);
            assert!(
                linf(&ku) < tol,
                "MITC3+ rotation ω={w:?}: linf(K·u) = {}, tol = {tol}",
                linf(&ku),
            );
        }
    }

    // --- MITC3+ patch tests + isotropy + no-spurious-modes (task 3392 step-9) ---

    #[test]
    fn mitc3_plus_membrane_patch_test_matches_analytical_energy() {
        // Uniform in-plane strain u_x = a·x, u_y = b·y → ε = (a, b, 0). The
        // bubble does not enter membrane and a constant membrane state does not
        // excite it, so MITC3+ reproduces the analytical membrane energy exactly.
        let mat = steel_like();
        let t = 0.05_f64;
        let a = 0.01_f64;
        let b = -0.005_f64;
        let k = shell_element_stiffness_mitc3_plus(&UNIT_TRI, t, &mat);

        const NDP: usize = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        u[NDP * 1] = a; // node1 at x=1 → u_x = a
        u[NDP * 2 + 1] = b; // node2 at y=1 → u_y = b

        let ku = matvec(&k, &u);
        let u_k: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();

        let d = plane_stress_d(&mat);
        let eps = [a, b, 0.0_f64];
        let d_eps = [
            d[0][0] * eps[0] + d[0][1] * eps[1],
            d[1][0] * eps[0] + d[1][1] * eps[1],
            0.0,
        ];
        let area = 0.5_f64;
        let u_analytical = 0.5 * (eps[0] * d_eps[0] + eps[1] * d_eps[1]) * t * area;
        let scale = u_analytical.abs().max(1.0);
        assert!(
            (u_k - u_analytical).abs() < 1e-9 * scale,
            "MITC3+ membrane patch: U_K={u_k}, U_analytical={u_analytical}",
        );
    }

    #[test]
    fn mitc3_plus_shear_patch_test_uniform_theta_y_matches_analytical_energy() {
        // Uniform θ_y = α → uniform covariant transverse-shear state. A constant
        // covariant shear samples identically at all six interior tying points,
        // so the MITC3+ assumed field (Eq. 9) has twist ĉ = 0 and reproduces the
        // constant state exactly; the nodal assumed-shear block therefore yields
        // the analytical shear energy 0.5·α²·κ·G·t·A.
        let mat = steel_like();
        let t = 0.05_f64;
        let alpha = 0.003_f64;
        let k = shell_element_stiffness_mitc3_plus(&UNIT_TRI, t, &mat);

        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        for node in 0..Mitc3Plus::N_NODES {
            u[Mitc3Plus::N_DOFS_PER_NODE * node + 4] = alpha; // θ_y
        }
        let ku = matvec(&k, &u);
        let u_k: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();

        let gmod = mat.shear_modulus();
        let kappa = 5.0_f64 / 6.0;
        let area = 0.5_f64;
        let u_analytical = 0.5 * alpha * alpha * kappa * gmod * t * area;
        let scale = u_analytical.abs().max(1.0);
        assert!(
            (u_k - u_analytical).abs() < 1e-9 * scale,
            "MITC3+ shear patch: U_K={u_k}, U_analytical={u_analytical}",
        );
    }

    #[test]
    fn mitc3_plus_singular_bubble_block_gets_zero_correction_and_finite_k() {
        // At t = 1e-110 the bending scale t³/12 underflows to 0.0, so the bubble
        // self-stiffness K_BB — pure bending — is the zero 2×2 block and
        // det(K_BB) = 0. The condensation must fall back to a zero correction
        // (K* = K_NN) instead of dividing by det(K_BB), leaving a finite,
        // symmetric K that still carries the exact membrane and shear energies.
        let mat = steel_like();
        let t = 1e-110_f64;
        assert_eq!(t * t * t, 0.0, "precondition: t³ must underflow to 0.0");
        let k = shell_element_stiffness_mitc3_plus(&UNIT_TRI, t, &mat);

        const N: usize = Mitc3Plus::N_DOFS;
        const NDP: usize = Mitc3Plus::N_DOFS_PER_NODE;
        for i in 0..N {
            for j in 0..N {
                let (kij, kji) = (k.get(i, j), k.get(j, i));
                assert!(kij.is_finite(), "K[{i}][{j}] = {kij} is not finite");
                assert!(
                    (kij - kji).abs() <= 1e-12 * kij.abs().max(kji.abs()),
                    "asymmetry at ({i},{j}): {kij} vs {kji}",
                );
            }
        }

        // The energies are ~1e-100, so both comparisons are relative: an absolute
        // `max(1.0)` scale would make them vacuous.
        let area = 0.5_f64;
        let energy = |u: &[f64; N]| -> f64 {
            let ku = matvec(&k, u);
            0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>()
        };

        let (a, b) = (0.01_f64, -0.005_f64);
        let mut u_mem = [0.0_f64; N];
        u_mem[NDP * 1] = a; // node1 at x=1 → u_x = a
        u_mem[NDP * 2 + 1] = b; // node2 at y=1 → u_y = b
        let d = plane_stress_d(&mat);
        let u_mem_analytical =
            0.5 * (a * (d[0][0] * a + d[0][1] * b) + b * (d[1][0] * a + d[1][1] * b)) * t * area;
        let u_mem_k = energy(&u_mem);
        assert!(
            (u_mem_k - u_mem_analytical).abs() <= 1e-9 * u_mem_analytical.abs(),
            "singular-K_BB membrane patch: U_K={u_mem_k}, U_analytical={u_mem_analytical}",
        );

        let alpha = 0.003_f64;
        let mut u_shear = [0.0_f64; N];
        for node in 0..Mitc3Plus::N_NODES {
            u_shear[NDP * node + 4] = alpha; // θ_y
        }
        let gmod = mat.shear_modulus();
        let kappa = 5.0_f64 / 6.0;
        let u_shear_analytical = 0.5 * alpha * alpha * kappa * gmod * t * area;
        let u_shear_k = energy(&u_shear);
        assert!(
            (u_shear_k - u_shear_analytical).abs() <= 1e-9 * u_shear_analytical.abs(),
            "singular-K_BB shear patch: U_K={u_shear_k}, U_analytical={u_shear_analytical}",
        );
    }

    #[test]
    fn mitc3_plus_strain_energy_invariant_under_global_rigid_rotation() {
        // Frame covariance / isotropy: ½uᵀKu invariant under a global rotation Q
        // of nodes + DOFs (MITC3+ is built in the local frame and block-rotated,
        // exactly as bare MITC3). Mirrors the bare-MITC3 frame-covariance test.
        let mat = steel_like();
        let t = 0.05_f64;
        let a = 0.01_f64;
        let b = -0.005_f64;
        let ndp = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u_orig = [0.0_f64; Mitc3Plus::N_DOFS];
        u_orig[ndp * 1] = a;
        u_orig[ndp * 2 + 1] = b;
        let k_orig = shell_element_stiffness_mitc3_plus(&UNIT_TRI, t, &mat);
        let ku_orig = matvec(&k_orig, &u_orig);
        let u_k_orig: f64 = 0.5
            * ku_orig
                .iter()
                .zip(u_orig.iter())
                .map(|(a, b)| a * b)
                .sum::<f64>();

        let q = tilted_q_for_shell_tests();
        let mut rot_nodes = [[0.0_f64; 3]; 3];
        for (ni, node) in UNIT_TRI.iter().enumerate() {
            for i in 0..3 {
                rot_nodes[ni][i] = q[i][0] * node[0] + q[i][1] * node[1] + q[i][2] * node[2];
            }
        }
        let mut u_rot = [0.0_f64; Mitc3Plus::N_DOFS];
        for node in 0..Mitc3Plus::N_NODES {
            for triple in 0..2 {
                let off = ndp * node + 3 * triple;
                let v = [u_orig[off], u_orig[off + 1], u_orig[off + 2]];
                for i in 0..3 {
                    u_rot[off + i] = q[i][0] * v[0] + q[i][1] * v[1] + q[i][2] * v[2];
                }
            }
        }
        let k_rot = shell_element_stiffness_mitc3_plus(&rot_nodes, t, &mat);
        let ku_rot = matvec(&k_rot, &u_rot);
        let u_k_rot: f64 = 0.5
            * ku_rot
                .iter()
                .zip(u_rot.iter())
                .map(|(a, b)| a * b)
                .sum::<f64>();
        let scale = u_k_orig.abs().max(1.0);
        assert!(
            (u_k_orig - u_k_rot).abs() < 1e-9 * scale,
            "MITC3+ frame covariance: U_orig={u_k_orig}, U_rot={u_k_rot}",
        );
    }

    #[test]
    fn mitc3_plus_strain_modes_have_strictly_positive_energy() {
        // No-spurious-modes proxy: representative membrane, bending, and shear
        // strain modes each carry strictly positive energy. K* is PSD (the
        // Schur complement of the PSD uncondensed matrix w.r.t. the SPD bubble
        // block) and these modes lie outside the rigid-body null space.
        let mat = steel_like();
        let t = 0.05_f64;
        let k = shell_element_stiffness_mitc3_plus(&UNIT_TRI, t, &mat);
        let ndp = Mitc3Plus::N_DOFS_PER_NODE;

        let mut u_m = [0.0_f64; Mitc3Plus::N_DOFS]; // membrane: u_x at node1
        u_m[ndp] = 1.0;
        let mut u_b = [0.0_f64; Mitc3Plus::N_DOFS]; // bending: θ_y at node1
        u_b[ndp + 4] = 1.0;
        let mut u_s = [0.0_f64; Mitc3Plus::N_DOFS]; // shear: u_z at node1
        u_s[ndp + 2] = 1.0;

        for (name, u) in [("membrane", u_m), ("bending", u_b), ("shear", u_s)] {
            let ku = matvec(&k, &u);
            let energy: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();
            assert!(
                energy > 1e-12,
                "MITC3+ {name} strain-mode energy = {energy}, expected strictly > 0",
            );
        }
    }

    // --- MITC3+ core mechanism: not bit-identical + shear-softening (task 3392 step-11) ---

    /// A distorted (non-right-isosceles) flat triangle in the xy-plane, to
    /// exercise the MITC3+ mechanism on a non-trivial constant Jacobian.
    const DISTORTED_TRI: [[f64; 3]; 3] = [[0.0, 0.0, 0.0], [1.3, 0.0, 0.0], [0.4, 0.9, 0.0]];

    #[test]
    fn mitc3_plus_is_not_bit_identical_to_bare_mitc3() {
        // MITC3+ swaps bare MITC3's edge-midpoint Eq. 5 assumed-shear field for
        // the interior-tying Eq. 9 field (six interior points A–F) — a different,
        // softer transverse-shear block. THAT swapped shear block (NOT a live
        // shear bubble: K_NB^shear ≡ 0 here, so condensation is a no-op and
        // K* = K_NN) makes at least one entry of K_mitc3+ differ from bare MITC3
        // by more than fp tolerance. Refutes the old "flat-facet bubble enrichment
        // is bit-identical to bare MITC3" claim (task 3349).
        let mat = steel_like();
        let t = 0.05_f64;
        for nodes in [&UNIT_TRI, &DISTORTED_TRI] {
            let k_bare = shell_element_stiffness(nodes, t, &mat);
            let k_plus = shell_element_stiffness_mitc3_plus(nodes, t, &mat);
            let k_max = k_bare
                .data
                .iter()
                .copied()
                .fold(0.0_f64, |a, x| a.max(x.abs()));
            let tol = 1e-9 * k_max.max(1.0);
            let max_diff = k_bare
                .data
                .iter()
                .zip(k_plus.data.iter())
                .fold(0.0_f64, |acc, (a, b)| acc.max((a - b).abs()));
            assert!(
                max_diff > tol,
                "MITC3+ must differ from bare MITC3 (max|ΔK| = {max_diff}, tol = {tol})",
            );
        }
    }

    #[test]
    fn mitc3_plus_softens_shear_dominated_modes_relative_to_bare() {
        // MITC3+ swaps bare MITC3's edge-midpoint Eq. 5 shear block for the
        // interior-tying Eq. 9 field (condensation is a no-op here: K_NB ≡ 0 ⇒
        // K* = K_NN). The Eq. 9 field under-represents the parasitic linear shear
        // these bending/shear-dominated modes induce, so it stores ≤ the energy of
        // the Eq. 5 block for the modes exercised below — the shear-locking-relief
        // gate. NOTE: this per-mode inequality is an EMPIRICALLY OBSERVED bound for
        // these specific modes, NOT a Schur-complement / general-theorem guarantee
        // (there is no proof that the Eq. 9 block is energy-≤ the Eq. 5 block for
        // every conceivable mode); it would need re-checking if the assumed field
        // is ever retuned.
        let mat = steel_like();
        let t = 0.05_f64;
        let ndp = Mitc3Plus::N_DOFS_PER_NODE;

        // A battery of bending/shear-dominated nodal modes. θ_x at node1 induces a
        // linearly-varying covariant shear; the Eq. 9 interior-tying field (twist
        // ĉ ≠ 0) under-represents it relative to bare MITC3's edge-midpoint Eq. 5
        // field, giving strictly lower stored energy for ≥ 1 of these modes.
        let mut m1 = [0.0_f64; Mitc3Plus::N_DOFS];
        m1[ndp + 3] = 1.0; // θ_x at node1
        let mut m2 = [0.0_f64; Mitc3Plus::N_DOFS];
        m2[2 * ndp + 4] = 1.0; // θ_y at node2
        let mut m3 = [0.0_f64; Mitc3Plus::N_DOFS];
        m3[ndp + 2] = 1.0; // u_z node1
        m3[2 * ndp + 3] = 0.5; // θ_x node2
        m3[ndp + 4] = -0.7; // θ_y node1
        let modes = [m1, m2, m3];

        let energy = |k: &ElementStiffness, u: &[f64; Mitc3Plus::N_DOFS]| -> f64 {
            0.5 * matvec(k, u).iter().zip(u.iter()).map(|(a, b)| a * b).sum::<f64>()
        };

        for nodes in [&UNIT_TRI, &DISTORTED_TRI] {
            let k_bare = shell_element_stiffness(nodes, t, &mat);
            let k_plus = shell_element_stiffness_mitc3_plus(nodes, t, &mat);
            let mut any_strictly_softer = false;
            for u in &modes {
                let e_bare = energy(&k_bare, u);
                let e_plus = energy(&k_plus, u);
                let scale = e_bare.abs().max(1.0);
                assert!(
                    e_plus <= e_bare + 1e-9 * scale,
                    "MITC3+ must not stiffen: e_plus={e_plus} > e_bare={e_bare}",
                );
                if (e_bare - e_plus) / scale > 1e-6 {
                    any_strictly_softer = true;
                }
            }
            assert!(
                any_strictly_softer,
                "MITC3+ must be strictly softer than bare for ≥1 shear/bending mode \
                 (nodes = {nodes:?})",
            );
        }
    }

    // --- Thickness scaling (step 19) ---

    #[test]
    fn shell_thickness_scaling_membrane_mode_doubles_with_t() {
        let mat = steel_like();
        let a = 0.01_f64;
        let b = -0.005_f64;
        let t = 0.05_f64;
        let ndp = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        u[ndp * 1 + 0] = a;
        u[ndp * 2 + 1] = b;

        let k1 = shell_element_stiffness(&UNIT_TRI, t, &mat);
        let k2 = shell_element_stiffness(&UNIT_TRI, 2.0 * t, &mat);
        let ku1 = matvec(&k1, &u);
        let ku2 = matvec(&k2, &u);

        for i in 0..Mitc3Plus::N_DOFS {
            let scale = ku1[i].abs().max(1.0);
            assert!(
                (ku2[i] - 2.0 * ku1[i]).abs() < 1e-9 * scale,
                "membrane scaling at DOF {i}: 2·K(t)·u = {}, K(2t)·u = {}",
                2.0 * ku1[i],
                ku2[i],
            );
        }
    }

    #[test]
    fn shell_thickness_scaling_shear_mode_doubles_with_t() {
        let mat = steel_like();
        let alpha = 0.003_f64;
        let t = 0.05_f64;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        for node in 0..Mitc3Plus::N_NODES {
            u[Mitc3Plus::N_DOFS_PER_NODE * node + 4] = alpha;
        }

        let k1 = shell_element_stiffness(&UNIT_TRI, t, &mat);
        let k2 = shell_element_stiffness(&UNIT_TRI, 2.0 * t, &mat);
        let ku1 = matvec(&k1, &u);
        let ku2 = matvec(&k2, &u);

        for i in 0..Mitc3Plus::N_DOFS {
            let scale = ku1[i].abs().max(1.0);
            assert!(
                (ku2[i] - 2.0 * ku1[i]).abs() < 1e-9 * scale,
                "shear scaling at DOF {i}: 2·K(t)·u = {}, K(2t)·u = {}",
                2.0 * ku1[i],
                ku2[i],
            );
        }
    }

    // --- Bending t³ thickness scaling (amendment: suggestion 4) ---

    /// Verifies the bending+shear energy partition by checking that K-energy at `t` and `2t`
    /// both match the analytical `c_b·t³ + c_s·t` formula, and that the measured ratio
    /// `U(2t)/U(t)` matches the analytical ratio.
    #[test]
    fn shell_thickness_scaling_bending_mode_scales_as_t_cubed() {
        // Use the bending-patch mode: θ_y(node_i) = α·x_i (node1→α, others→0).
        // Energy: U = 0.5·α²·D_pl[0][0]·(t³/12)·A + 0.5·(α/2)²·κ·G·t·A
        //           = C_b·t³ + C_s·t
        // For t large enough, C_b·t³ >> C_s·t and the ratio U(2t)/U(t) → 8.
        //
        // Direct algebraic test: assert U(2t)/U(t) = (8·C_b·t³ + 2·C_s·t) / (C_b·t³ + C_s·t)
        // matches the ratio measured from K. We verify K(2t)·u entries scale
        // correctly against the analytical formula, which is the cleanest check.
        let mat = steel_like();
        let alpha = 0.002_f64;
        let ndp = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        u[ndp * 1 + 4] = alpha; // θ_y at node 1 (x=1)

        let d = plane_stress_d(&mat);
        let g = mat.shear_modulus();
        let kappa = 5.0_f64 / 6.0;
        let area = 0.5_f64;

        for &t in &[0.01_f64, 0.05, 0.1, 0.5] {
            let k1 = shell_element_stiffness(&UNIT_TRI, t, &mat);
            let k2 = shell_element_stiffness(&UNIT_TRI, 2.0 * t, &mat);

            let ku1 = matvec(&k1, &u);
            let ku2 = matvec(&k2, &u);
            let uk1: f64 = 0.5
                * ku1
                    .iter()
                    .zip(u.iter())
                    .map(|(ki, ui)| ki * ui)
                    .sum::<f64>();
            let uk2: f64 = 0.5
                * ku2
                    .iter()
                    .zip(u.iter())
                    .map(|(ki, ui)| ki * ui)
                    .sum::<f64>();

            // Analytical energies: C_b·t³ + C_s·t and C_b·(2t)³ + C_s·(2t)
            let c_b = 0.5 * alpha * alpha * d[0][0] * (1.0 / 12.0) * area;
            let c_s = 0.5 * (alpha / 2.0) * (alpha / 2.0) * kappa * g * area;
            let u_anal1 = c_b * t.powi(3) + c_s * t;
            let u_anal2 = c_b * (2.0 * t).powi(3) + c_s * (2.0 * t);

            // K-energy must match the analytical formula at both t and 2t.
            let scale1 = u_anal1.abs().max(1e-30);
            let scale2 = u_anal2.abs().max(1e-30);
            assert!(
                (uk1 - u_anal1).abs() < 1e-9 * scale1,
                "t={t}: U_K={uk1}, U_anal={u_anal1}",
            );
            assert!(
                (uk2 - u_anal2).abs() < 1e-9 * scale2,
                "t={t}: U_K(2t)={uk2}, U_anal(2t)={u_anal2}",
            );

            // The ratio U(2t)/U(t) = (8·C_b·t³ + 2·C_s·t) / (C_b·t³ + C_s·t).
            // This lies strictly between 2 (shear-dominated) and 8 (bending-dominated).
            // We verify the measured ratio matches the analytical ratio.
            let ratio_anal = u_anal2 / u_anal1;
            let ratio_meas = uk2 / uk1;
            let scale_r = ratio_anal.abs().max(1.0);
            assert!(
                (ratio_meas - ratio_anal).abs() < 1e-6 * scale_r,
                "t={t}: ratio U(2t)/U(t) measured={ratio_meas} vs analytical={ratio_anal}",
            );
        }
    }

    // --- Frame covariance (step 21) ---

    #[test]
    fn shell_strain_energy_invariant_under_global_rigid_rotation() {
        // Membrane mode on xy-plane triangle.
        let mat = steel_like();
        let t = 0.05_f64;
        let a = 0.01_f64;
        let b = -0.005_f64;
        let ndp = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u_orig = [0.0_f64; Mitc3Plus::N_DOFS];
        u_orig[ndp * 1 + 0] = a;
        u_orig[ndp * 2 + 1] = b;
        let k_orig = shell_element_stiffness(&UNIT_TRI, t, &mat);
        let ku_orig = matvec(&k_orig, &u_orig);
        let u_k_orig: f64 = 0.5
            * ku_orig
                .iter()
                .zip(u_orig.iter())
                .map(|(a, b)| a * b)
                .sum::<f64>();

        // Global rotation Q = Ry(45°) · Rz(30°) — shared fixture, single source of
        // truth in `elements::shell_frame::test_support::tilted_q_for_shell_tests`.
        let q = tilted_q_for_shell_tests();

        // Rotate nodes
        let mut rot_nodes = [[0.0_f64; 3]; 3];
        for (ni, node) in UNIT_TRI.iter().enumerate() {
            for i in 0..3 {
                rot_nodes[ni][i] = q[i][0] * node[0] + q[i][1] * node[1] + q[i][2] * node[2];
            }
        }

        // Rotate DOFs: each (u triple) and (θ triple) by Q
        let ndp = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u_rot = [0.0_f64; Mitc3Plus::N_DOFS];
        for node in 0..Mitc3Plus::N_NODES {
            for triple in 0..2 {
                // 0=displacements, 1=rotations
                let off = ndp * node + 3 * triple;
                let v = [u_orig[off], u_orig[off + 1], u_orig[off + 2]];
                for i in 0..3 {
                    u_rot[off + i] = q[i][0] * v[0] + q[i][1] * v[1] + q[i][2] * v[2];
                }
            }
        }

        let k_rot = shell_element_stiffness(&rot_nodes, t, &mat);
        let ku_rot = matvec(&k_rot, &u_rot);
        let u_k_rot: f64 = 0.5
            * ku_rot
                .iter()
                .zip(u_rot.iter())
                .map(|(a, b)| a * b)
                .sum::<f64>();

        let scale = u_k_orig.abs().max(1.0);
        assert!(
            (u_k_orig - u_k_rot).abs() < 1e-9 * scale,
            "frame covariance: U_orig={u_k_orig}, U_rot={u_k_rot}, diff={}",
            (u_k_orig - u_k_rot).abs(),
        );
    }

    // --- Transverse-shear patch test (step 9) ---

    #[test]
    fn shell_transverse_shear_patch_test_uniform_theta_y_matches_analytical_energy() {
        // Uniform θ_y = α at all nodes → uniform γ_xz = α, γ_yz = 0.
        // U_analytical = 0.5 · α² · κ · G · t · A.
        let mat = steel_like();
        let t = 0.05_f64;
        let alpha = 0.003_f64;
        let k = shell_element_stiffness(&UNIT_TRI, t, &mat);

        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        for node in 0..Mitc3Plus::N_NODES {
            u[Mitc3Plus::N_DOFS_PER_NODE * node + 4] = alpha; // θ_y
        }

        let ku = matvec(&k, &u);
        let u_k: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();

        let g = mat.shear_modulus();
        let kappa = 5.0_f64 / 6.0;
        let area = 0.5_f64;
        let u_analytical = 0.5 * alpha * alpha * kappa * g * t * area;

        let scale = u_analytical.abs().max(1.0);
        assert!(
            (u_k - u_analytical).abs() < 1e-9 * scale,
            "U_K={u_k}, U_analytical={u_analytical}, rel_err={}",
            (u_k - u_analytical).abs() / scale,
        );
    }

    // --- Bending patch test (step 11) ---

    #[test]
    fn shell_bending_patch_test_linear_theta_y_matches_analytical_total_energy() {
        // θ_y(node_i) = α · x_i: node0→0, node1→α, node2→0.
        // Curvature κ_xx = -α (uniform), MITC3 projects γ_xz to constant α/2.
        // U_total = 0.5·α²·D_pl[0][0]·(t³/12)·A + 0.5·(α/2)²·κ·G·t·A.
        let mat = steel_like();
        let t = 0.05_f64;
        let alpha = 0.002_f64;
        let k = shell_element_stiffness(&UNIT_TRI, t, &mat);

        let ndp = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        // node0 at x=0: θ_y = 0
        // node1 at x=1: θ_y = α
        u[ndp * 1 + 4] = alpha * 1.0;
        // node2 at x=0: θ_y = 0

        let ku = matvec(&k, &u);
        let u_k: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();

        let d = plane_stress_d(&mat);
        let g = mat.shear_modulus();
        let kappa = 5.0_f64 / 6.0;
        let area = 0.5_f64;
        let u_bending = 0.5 * alpha * alpha * d[0][0] * (t * t * t / 12.0) * area;
        let u_shear = 0.5 * (alpha / 2.0) * (alpha / 2.0) * kappa * g * t * area;
        let u_analytical = u_bending + u_shear;

        let scale = u_analytical.abs().max(1.0);
        assert!(
            (u_k - u_analytical).abs() < 1e-9 * scale,
            "U_K={u_k}, U_analytical={u_analytical} (bending={u_bending}, shear={u_shear}), rel_err={}",
            (u_k - u_analytical).abs() / scale,
        );
    }

    // --- Tilted-frame block rotation test ---

    #[test]
    fn shell_tilted_frame_block_rotation_matches_q_kflat_qt() {
        // # Why this test exists
        //
        // `shell_element_stiffness` assembles K in a local mid-surface frame and
        // rotates each 3×3 sub-block to global via:
        //
        //   K_global[a..a+3, b..b+3] = Rᵀ · K_loc[a..a+3, b..b+3] · R
        //
        // where `R = frame.r` has rows = local basis vectors expressed in global
        // coordinates (`x_local = R · x_global`).
        //
        // All four existing patch tests (membrane, shear, bending, thickness) use
        // UNIT_TRI in the xy-plane, giving R = I, so the rotation block is a no-op.
        // The existing `shell_strain_energy_invariant_under_global_rigid_rotation`
        // checks only the scalar ½ uᵀ K u: because K is symmetric, a transpose flip
        // (R · sub · Rᵀ instead of Rᵀ · sub · R) leaves energy invariant for any
        // symmetric K and is therefore invisible to that test.
        //
        // # Why the equality K_tilted[block] = Q · K_flat[block] · Qᵀ holds
        //
        // For the tilted triangle Q·UNIT_TRI, `build_shell_frame` produces
        //   e1_tilted = Q·e_x,  e2_tilted = Q·e_y,  e3_tilted = Q·e_z
        // so R_tilted[i][j] = Q[j][i], i.e. R_tilted = Qᵀ.
        //
        // The local 2D coordinates used to build K_local are
        //   x_loc = R_tilted · (Q·node) = Qᵀ·Q·node = node
        // so K_local_tilted ≡ K_local_flat (up to float rounding).
        //
        // Therefore:
        //   K_global_flat   = Iᵀ · K_local · I             = K_local
        //   K_global_tilted = (Qᵀ)ᵀ · K_local · Qᵀ        = Q · K_local · Qᵀ
        //                   = Q · K_global_flat · Qᵀ
        //
        // # What bugs this catches that the energy invariant misses
        //
        // If the production loop applied R · sub · Rᵀ (transpose flip), the tilted
        // result would be Qᵀ · K_local · Q ≠ Q · K_local · Qᵀ for the generic
        // Q = Ry(45°)·Rz(30°) used here (no zero entries in any row/column).
        // A sign flip on any row or column of R propagates to a specific 3×3 block
        // entry and is equally caught by per-entry comparison.

        let mat = steel_like();
        let t = 0.05_f64;

        // --- Step 1: flat (xy-plane) stiffness; R_flat = I, so K_flat = K_local ---
        let k_flat = shell_element_stiffness(&UNIT_TRI, t, &mat);

        // --- Step 2: build Q = Ry(45°) · Rz(30°) — shared fixture ---
        let q = tilted_q_for_shell_tests();

        // --- Step 3: tilt the triangle nodes by Q ---
        let mut tilted_nodes = [[0.0_f64; 3]; 3];
        for (ni, node) in UNIT_TRI.iter().enumerate() {
            for i in 0..3 {
                tilted_nodes[ni][i] = q[i][0] * node[0] + q[i][1] * node[1] + q[i][2] * node[2];
            }
        }

        // --- Step 4: stiffness for tilted triangle ---
        let k_tilted = shell_element_stiffness(&tilted_nodes, t, &mat);

        // --- Step 5: pre-compute Qᵀ and the test's own 3×3 product (C = A · B) ---
        fn mat3_mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
            let mut c = [[0.0_f64; 3]; 3];
            for i in 0..3 {
                for j in 0..3 {
                    for k in 0..3 {
                        c[i][j] += a[i][k] * b[k][j];
                    }
                }
            }
            c
        }
        let qt = [
            [q[0][0], q[1][0], q[2][0]],
            [q[0][1], q[1][1], q[2][1]],
            [q[0][2], q[1][2], q[2][2]],
        ];

        // --- Step 6: per-block assertion: K_tilted[bi,bj] == Q · K_flat[bi,bj] · Qᵀ ---
        // n_blocks = 2 * N_NODES = 6 (displacement triple + rotation triple per node),
        // mirroring the rotation-block loop in shell_element_stiffness (lines 464-486).
        let n_blocks = 2 * Mitc3Plus::N_NODES; // 6
        for bi in 0..n_blocks {
            for bj in 0..n_blocks {
                // Extract 3×3 sub-block from k_flat
                let mut sub_flat = [[0.0_f64; 3]; 3];
                for p in 0..3 {
                    for qq in 0..3 {
                        sub_flat[p][qq] = k_flat.get(3 * bi + p, 3 * bj + qq);
                    }
                }
                // expected = Q · sub_flat · Qᵀ
                let q_sub = mat3_mul(&q, &sub_flat);
                let expected_block = mat3_mul(&q_sub, &qt);

                // Compare entry-by-entry with relative tolerance 1e-9 · max(|expected|, 1.0)
                for p in 0..3 {
                    for qq in 0..3 {
                        let actual = k_tilted.get(3 * bi + p, 3 * bj + qq);
                        let expected = expected_block[p][qq];
                        let tol = 1e-9 * expected.abs().max(1.0);
                        assert!(
                            (actual - expected).abs() < tol,
                            "block ({bi},{bj}) entry ({p},{qq}): \
                             actual={actual:.6e}, expected={expected:.6e}, \
                             diff={:.6e}",
                            (actual - expected).abs(),
                        );
                    }
                }
            }
        }
    }

    // ====================================================================
    // Degenerate (continuum-based) shell element (task 4068): per-node
    // directors + a varying Jacobian, carrying the MITC3+ assumed transverse
    // shear (task 3392). Tested on a CURVED patch (non-coplanar directors) so
    // the varying J is exercised — states the flat constant-J element cannot
    // reach. Sibling of `shell_element_stiffness_mitc3_plus` above.
    // ====================================================================

    /// Non-coplanar (radially tilted) per-node unit directors on the UNIT_TRI
    /// mid-surface: V_0 = +z, V_1 and V_2 tilted 30° outward. Non-parallel ⇒ the
    /// degenerate Jacobian varies in ζ and (ξ,η) — a curved patch whose curvature
    /// is carried by the directors (the mid-surface itself stays planar, which
    /// keeps the rigid-mode arithmetic clean while still exercising the varying J).
    fn curved_directors() -> [[f64; 3]; 3] {
        let c30 = 30.0_f64.to_radians().cos();
        let s30 = 30.0_f64.to_radians().sin();
        [[0.0, 0.0, 1.0], [s30, 0.0, c30], [0.0, s30, c30]]
    }

    #[test]
    fn degenerate_stiffness_is_18x18_symmetric_finite_with_rigid_body_null_space() {
        let mat = steel_like();
        let t = 0.05_f64;
        let directors = curved_directors();
        let thicknesses = [t; 3];
        let k = shell_element_stiffness_degenerate(&UNIT_TRI, &directors, &thicknesses, &mat);

        // (i) Shape: 18×18 after static condensation of the 2 bubble DOFs.
        assert_eq!(
            k.n_dofs,
            Mitc3Plus::N_DOFS,
            "degenerate element must condense to N_DOFS = 18"
        );
        assert_eq!(
            k.data.len(),
            Mitc3Plus::N_DOFS * Mitc3Plus::N_DOFS,
            "degenerate data length must be 18×18 = 324"
        );

        // (ii) Entrywise finite + symmetric to 1e-9 relative.
        for i in 0..Mitc3Plus::N_DOFS {
            for j in 0..Mitc3Plus::N_DOFS {
                let kij = k.get(i, j);
                let kji = k.get(j, i);
                assert!(kij.is_finite(), "degenerate K[{i}][{j}] = {kij} is not finite");
                let scale = kij.abs().max(kji.abs()).max(1.0);
                assert!(
                    (kij - kji).abs() < 1e-9 * scale,
                    "degenerate asymmetry at ({i},{j}): {kij} vs {kji}",
                );
            }
        }

        // (iii) Rigid-body null space on the CURVED patch. The degenerate
        // rigid-rotation mode u_i = ω×(x_i−c), θ_i = ω is strain-free for ANY
        // directors: u_h(ξ,η,ζ) ≡ ω×(X−c), so the velocity gradient is skew(ω)
        // (symmetric strain 0) and the exact covariant shear vanishes too.
        let k_max = k.data.iter().copied().fold(0.0_f64, |a, x| a.max(x.abs()));
        let tol = 1e-9 * k_max.max(1.0);

        // (a) Rigid translations along each global axis.
        for axis in 0..3 {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                u[Mitc3Plus::N_DOFS_PER_NODE * node + axis] = 1.0;
            }
            let ku = matvec(&k, &u);
            assert!(
                linf(&ku) < tol,
                "degenerate translation axis {axis}: linf(K·u) = {}, tol = {tol}",
                linf(&ku),
            );
        }

        // (b) Rigid rotations about the mid-surface centroid.
        let c = [1.0 / 3.0_f64, 1.0 / 3.0, 0.0_f64];
        let omega = [[1.0_f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        for &w in &omega {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                let dx = [
                    UNIT_TRI[node][0] - c[0],
                    UNIT_TRI[node][1] - c[1],
                    UNIT_TRI[node][2] - c[2],
                ];
                let ndp = Mitc3Plus::N_DOFS_PER_NODE;
                u[ndp * node + 0] = w[1] * dx[2] - w[2] * dx[1];
                u[ndp * node + 1] = w[2] * dx[0] - w[0] * dx[2];
                u[ndp * node + 2] = w[0] * dx[1] - w[1] * dx[0];
                u[ndp * node + 3] = w[0];
                u[ndp * node + 4] = w[1];
                u[ndp * node + 5] = w[2];
            }
            let ku = matvec(&k, &u);
            assert!(
                linf(&ku) < tol,
                "degenerate rotation ω={w:?}: linf(K·u) = {}, tol = {tol}",
                linf(&ku),
            );
        }
    }

    // --- Degenerate patch tests (task 4068 step-13): the standard degenerated-
    // shell consistency acceptance tests, on a FLAT patch (directors ∥ facet
    // normal, uniform thickness) so the closed-form analytical energy is exact.
    // Mirror the MITC3+ membrane patch test and the bare-MITC3 bending patch
    // test — driving the degenerate element with constant in-plane strain and
    // with a constant-curvature (linear-θ) field, respectively.

    /// Flat-patch directors (∥ +z facet normal) + uniform thickness — the
    /// constant-Jacobian configuration in which the degenerate element's
    /// 2-point-Gauss-in-ζ through-thickness integral reproduces the closed-form
    /// `t` (membrane) and `t³/12` (bending) factors exactly.
    fn flat_patch_directors() -> [[f64; 3]; 3] {
        [[0.0, 0.0, 1.0]; 3]
    }

    #[test]
    fn degenerate_membrane_patch_test_matches_analytical_energy() {
        // Uniform in-plane strain u_x = a·x, u_y = b·y → ε = (a, b, 0). The
        // degenerate membrane B reproduces the constant strain and the in-plane
        // rule × 2-pt Gauss in ζ integrates the (constant) membrane integrand
        // exactly, so ½uᵀKu equals the analytical membrane energy.
        let mat = steel_like();
        let t = 0.05_f64;
        let a = 0.01_f64;
        let b = -0.005_f64;
        let directors = flat_patch_directors();
        let thicknesses = [t; 3];
        let k = shell_element_stiffness_degenerate(&UNIT_TRI, &directors, &thicknesses, &mat);

        const NDP: usize = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        u[NDP] = a; // node1 at x=1 → u_x = a
        u[NDP * 2 + 1] = b; // node2 at y=1 → u_y = b

        let ku = matvec(&k, &u);
        let u_k: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();

        let d = plane_stress_d(&mat);
        let eps = [a, b, 0.0_f64];
        let d_eps = [
            d[0][0] * eps[0] + d[0][1] * eps[1],
            d[1][0] * eps[0] + d[1][1] * eps[1],
            0.0,
        ];
        let area = 0.5_f64;
        let u_analytical = 0.5 * (eps[0] * d_eps[0] + eps[1] * d_eps[1]) * t * area;
        let scale = u_analytical.abs().max(1.0);
        assert!(
            (u_k - u_analytical).abs() < 1e-9 * scale,
            "degenerate membrane patch: U_K={u_k}, U_analytical={u_analytical}",
        );
    }

    #[test]
    fn degenerate_bending_patch_test_linear_theta_y_matches_analytical_total_energy() {
        // Constant-curvature field θ_y(node_i) = α·x_i (node0→0, node1→α,
        // node2→0): uniform curvature κ_xx = α plus the carried MITC3+
        // assumed-shear projection of the linear physical shear γ_xz = α·x to the
        // constant α/2 (verified: the MITC3+ interior-tying field, like bare
        // MITC3's edge field, averages a linear shear to its midpoint value). So
        //   U_total = ½·α²·D_pl[0][0]·(t³/12)·A  +  ½·(α/2)²·κ·G·t·A
        // and the degenerate element (which integrates bending via 2-pt Gauss in
        // ζ, exact for the ζ² integrand) reproduces it. On this flat patch the
        // element is numerically identical to flat MITC3+ for this mode.
        let mat = steel_like();
        let t = 0.05_f64;
        let alpha = 0.002_f64;
        let directors = flat_patch_directors();
        let thicknesses = [t; 3];
        let k = shell_element_stiffness_degenerate(&UNIT_TRI, &directors, &thicknesses, &mat);

        const NDP: usize = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        u[NDP + 4] = alpha; // θ_y = α at node1 (x=1) → θ_y = α·x

        let ku = matvec(&k, &u);
        let u_k: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();

        let d = plane_stress_d(&mat);
        let g = mat.shear_modulus();
        let kappa = 5.0_f64 / 6.0;
        let area = 0.5_f64;
        let u_bending = 0.5 * alpha * alpha * d[0][0] * (t * t * t / 12.0) * area;
        let u_shear = 0.5 * (alpha / 2.0) * (alpha / 2.0) * kappa * g * t * area;
        let u_analytical = u_bending + u_shear;
        let scale = u_analytical.abs().max(1.0);
        assert!(
            (u_k - u_analytical).abs() < 1e-9 * scale,
            "degenerate bending patch: U_K={u_k}, U_analytical={u_analytical} \
             (bending={u_bending}, shear={u_shear}), rel_err={}",
            (u_k - u_analytical).abs() / scale,
        );
    }

    // --- Task 4069: ANS-membrane degenerate stiffness acceptance tests. The
    // additive shell_element_stiffness_degenerate_ans swaps only the membrane part
    // of B_mb for the assumed-natural-strain membrane field; these mirror the
    // non-ANS degenerate acceptance tests above to pin the same well-posedness
    // (18×18, symmetric, finite, 6-dim rigid null space) and the constant-strain
    // membrane patch-test energy on a flat (constant-Jacobian) configuration where
    // the ANS membrane reduces to the displacement membrane. ---

    #[test]
    fn degenerate_ans_stiffness_is_18x18_symmetric_finite_with_rigid_body_null_space() {
        let mat = steel_like();
        let t = 0.05_f64;
        let directors = curved_directors();
        let thicknesses = [t; 3];
        let k = shell_element_stiffness_degenerate_ans(&UNIT_TRI, &directors, &thicknesses, &mat);

        // (i) Shape: 18×18 after static condensation of the 2 bubble DOFs.
        assert_eq!(
            k.n_dofs,
            Mitc3Plus::N_DOFS,
            "ANS degenerate element must condense to N_DOFS = 18"
        );
        assert_eq!(
            k.data.len(),
            Mitc3Plus::N_DOFS * Mitc3Plus::N_DOFS,
            "ANS degenerate data length must be 18×18 = 324"
        );

        // (ii) Entrywise finite + symmetric to 1e-9 relative.
        for i in 0..Mitc3Plus::N_DOFS {
            for j in 0..Mitc3Plus::N_DOFS {
                let kij = k.get(i, j);
                let kji = k.get(j, i);
                assert!(kij.is_finite(), "ANS degenerate K[{i}][{j}] = {kij} is not finite");
                let scale = kij.abs().max(kji.abs()).max(1.0);
                assert!(
                    (kij - kji).abs() < 1e-9 * scale,
                    "ANS degenerate asymmetry at ({i},{j}): {kij} vs {kji}",
                );
            }
        }

        // (iii) Rigid-body null space on the CURVED patch (3 translations + 3
        // rotations about the mid-surface centroid). The ANS membrane annihilates
        // any rigid mode (covariant membrane strain is the genuine strain); the
        // displacement bending remainder and transverse shear are unchanged from
        // the non-ANS substrate, so the 6-dim null space is preserved.
        let k_max = k.data.iter().copied().fold(0.0_f64, |a, x| a.max(x.abs()));
        let tol = 1e-9 * k_max.max(1.0);

        for axis in 0..3 {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                u[Mitc3Plus::N_DOFS_PER_NODE * node + axis] = 1.0;
            }
            let ku = matvec(&k, &u);
            assert!(
                linf(&ku) < tol,
                "ANS degenerate translation axis {axis}: linf(K·u) = {}, tol = {tol}",
                linf(&ku),
            );
        }

        let c = [1.0 / 3.0_f64, 1.0 / 3.0, 0.0_f64];
        let omega = [[1.0_f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        for &w in &omega {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                let dx = [
                    UNIT_TRI[node][0] - c[0],
                    UNIT_TRI[node][1] - c[1],
                    UNIT_TRI[node][2] - c[2],
                ];
                let ndp = Mitc3Plus::N_DOFS_PER_NODE;
                u[ndp * node] = w[1] * dx[2] - w[2] * dx[1];
                u[ndp * node + 1] = w[2] * dx[0] - w[0] * dx[2];
                u[ndp * node + 2] = w[0] * dx[1] - w[1] * dx[0];
                u[ndp * node + 3] = w[0];
                u[ndp * node + 4] = w[1];
                u[ndp * node + 5] = w[2];
            }
            let ku = matvec(&k, &u);
            assert!(
                linf(&ku) < tol,
                "ANS degenerate rotation ω={w:?}: linf(K·u) = {}, tol = {tol}",
                linf(&ku),
            );
        }
    }

    #[test]
    fn degenerate_ans_membrane_patch_test_matches_analytical_energy() {
        // On a flat (constant-Jacobian) patch the ANS membrane reduces to the
        // displacement membrane (flat-inertness anchor), so the constant in-plane
        // strain u_x = a·x, u_y = b·y reproduces the analytical membrane energy
        // exactly — the ANS wiring must not perturb the flat patch test.
        let mat = steel_like();
        let t = 0.05_f64;
        let a = 0.01_f64;
        let b = -0.005_f64;
        let directors = flat_patch_directors();
        let thicknesses = [t; 3];
        let k = shell_element_stiffness_degenerate_ans(&UNIT_TRI, &directors, &thicknesses, &mat);

        const NDP: usize = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        u[NDP] = a; // node1 at x=1 → u_x = a
        u[NDP * 2 + 1] = b; // node2 at y=1 → u_y = b

        let ku = matvec(&k, &u);
        let u_k: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();

        let d = plane_stress_d(&mat);
        let eps = [a, b, 0.0_f64];
        let d_eps = [
            d[0][0] * eps[0] + d[0][1] * eps[1],
            d[1][0] * eps[0] + d[1][1] * eps[1],
            0.0,
        ];
        let area = 0.5_f64;
        let u_analytical = 0.5 * (eps[0] * d_eps[0] + eps[1] * d_eps[1]) * t * area;
        let scale = u_analytical.abs().max(1.0);
        assert!(
            (u_k - u_analytical).abs() < 1e-9 * scale,
            "ANS degenerate membrane patch: U_K={u_k}, U_analytical={u_analytical}",
        );
    }

    // --- Degenerate element-quality acceptance tests (task 4068 steps 15–19):
    // isotropy, no spurious zero-energy modes, and bit-compatible flat-reduction.
    // These mirror the standard degenerated-shell acceptance suite. ---

    /// All `n_dofs` eigenvalues of an element stiffness matrix, ascending by
    /// `|λ|`. Reuses the crate's dense generalized eigensolver (the "dense path",
    /// [`crate::eigensolve::solve_eigen_dense`]) with `B = I`, so the generalized
    /// problem `K φ = λ I φ` collapses to the standard symmetric spectrum. Used by
    /// the isotropy (spectra-coincide) and no-spurious-modes (kernel-count) tests.
    fn element_eigenvalues(k: &ElementStiffness) -> Vec<f64> {
        use crate::eigensolve::{EigenSolverOptions, solve_eigen_dense};
        use faer::sparse::{SparseRowMat, Triplet};
        let n = k.n_dofs;
        let mut k_trips: Vec<Triplet<usize, usize, f64>> = Vec::with_capacity(n * n);
        for i in 0..n {
            for j in 0..n {
                let v = k.get(i, j);
                if v != 0.0 {
                    k_trips.push(Triplet::new(i, j, v));
                }
            }
        }
        let k_sp = SparseRowMat::try_new_from_triplets(n, n, &k_trips).unwrap();
        let id_trips: Vec<Triplet<usize, usize, f64>> =
            (0..n).map(|i| Triplet::new(i, i, 1.0)).collect();
        let id_sp = SparseRowMat::try_new_from_triplets(n, n, &id_trips).unwrap();
        let opts = EigenSolverOptions {
            n_modes: n,
            ..Default::default()
        };
        let res = solve_eigen_dense(&k_sp, &id_sp, opts);
        assert_eq!(
            res.eigenvalues.len(),
            n,
            "dense eigensolve must recover all {n} eigenvalues with B = I (got {})",
            res.eigenvalues.len(),
        );
        res.eigenvalues
    }

    /// Max absolute entry of an element stiffness matrix (the matrix scale used
    /// for relative tolerances).
    fn element_k_max(k: &ElementStiffness) -> f64 {
        k.data.iter().copied().fold(0.0_f64, |a, x| a.max(x.abs()))
    }

    /// Equilateral triangle in the xy-plane (unit edge), so a cyclic node
    /// permutation is a true 120° in-plane symmetry of the element — an isotropic
    /// element must give the identical eigenvalue spectrum under it. Directors are
    /// the facet normal `+z`.
    fn equilateral_tri() -> [[f64; 3]; 3] {
        let h = 3.0_f64.sqrt() / 2.0;
        [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.5, h, 0.0]]
    }

    #[test]
    fn degenerate_element_is_isotropic_eigenvalue_spectra_coincide() {
        // Frame-invariance / isotropy: an isotropic element's energy is independent
        // of in-plane orientation and node labeling, so its eigenvalue spectrum is
        // invariant under (a) a rigid 3D rotation of the element and (b) a cyclic
        // node permutation. Both transforms are orthogonal similarities of K
        // (K → T K Tᵀ, T orthogonal/permutation), which preserve eigenvalues
        // exactly; any in-plane-direction or node-labeling bias in the lamina
        // frame / quadrature would break the spectrum match.
        let mat = steel_like();
        let t = 0.05_f64;
        let nodes = equilateral_tri();
        let directors = [[0.0, 0.0, 1.0]; 3]; // facet normal
        let thicknesses = [t; 3];
        let k_orig = shell_element_stiffness_degenerate(&nodes, &directors, &thicknesses, &mat);
        let eig_orig = element_eigenvalues(&k_orig);
        let k_max = element_k_max(&k_orig);
        let tol = 1e-9 * k_max.max(1.0);

        // (a) Rigid 3D rotation: rotate nodes AND directors by Q (directors are the
        // facet normal, which rotates with the element).
        let q = tilted_q_for_shell_tests();
        let rotate = |v: [f64; 3]| -> [f64; 3] {
            [
                q[0][0] * v[0] + q[0][1] * v[1] + q[0][2] * v[2],
                q[1][0] * v[0] + q[1][1] * v[1] + q[1][2] * v[2],
                q[2][0] * v[0] + q[2][1] * v[1] + q[2][2] * v[2],
            ]
        };
        let rot_nodes = [rotate(nodes[0]), rotate(nodes[1]), rotate(nodes[2])];
        let rot_dirs = [
            rotate(directors[0]),
            rotate(directors[1]),
            rotate(directors[2]),
        ];
        let k_rot = shell_element_stiffness_degenerate(&rot_nodes, &rot_dirs, &thicknesses, &mat);
        let eig_rot = element_eigenvalues(&k_rot);
        for (i, (&a, &b)) in eig_orig.iter().zip(eig_rot.iter()).enumerate() {
            assert!(
                (a - b).abs() < tol,
                "isotropy under 3D rotation: spectrum[{i}] = {a} vs {b} (tol {tol})",
            );
        }

        // (b) Cyclic node permutation [0,1,2] → [1,2,0] (a 120° symmetry of the
        // equilateral triangle): same element, relabeled nodes ⇒ same spectrum.
        let perm = [1_usize, 2, 0];
        let perm_nodes = [nodes[perm[0]], nodes[perm[1]], nodes[perm[2]]];
        let perm_dirs = [
            directors[perm[0]],
            directors[perm[1]],
            directors[perm[2]],
        ];
        let perm_th = [
            thicknesses[perm[0]],
            thicknesses[perm[1]],
            thicknesses[perm[2]],
        ];
        let k_perm = shell_element_stiffness_degenerate(&perm_nodes, &perm_dirs, &perm_th, &mat);
        let eig_perm = element_eigenvalues(&k_perm);
        for (i, (&a, &b)) in eig_orig.iter().zip(eig_perm.iter()).enumerate() {
            assert!(
                (a - b).abs() < tol,
                "isotropy under cyclic node permutation: spectrum[{i}] = {a} vs {b} (tol {tol})",
            );
        }
    }

    /// The 6 rigid-body modes of a three-node shell element on `nodes`: 3 rigid
    /// translations along the global axes and 3 rigid rotations about the
    /// mid-surface centroid `c` (`u_i = ω×(x_i−c)`, `θ_i = ω`).
    fn rigid_body_modes(nodes: &[[f64; 3]; 3]) -> Vec<[f64; Mitc3Plus::N_DOFS]> {
        const NDP: usize = Mitc3Plus::N_DOFS_PER_NODE;
        let mut modes: Vec<[f64; Mitc3Plus::N_DOFS]> = Vec::with_capacity(6);
        for axis in 0..3 {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                u[NDP * node + axis] = 1.0;
            }
            modes.push(u);
        }
        let c = [
            (nodes[0][0] + nodes[1][0] + nodes[2][0]) / 3.0,
            (nodes[0][1] + nodes[1][1] + nodes[2][1]) / 3.0,
            (nodes[0][2] + nodes[1][2] + nodes[2][2]) / 3.0,
        ];
        for w in [[1.0_f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
            let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
            for node in 0..Mitc3Plus::N_NODES {
                let dx = [
                    nodes[node][0] - c[0],
                    nodes[node][1] - c[1],
                    nodes[node][2] - c[2],
                ];
                u[NDP * node] = w[1] * dx[2] - w[2] * dx[1];
                u[NDP * node + 1] = w[2] * dx[0] - w[0] * dx[2];
                u[NDP * node + 2] = w[0] * dx[1] - w[1] * dx[0];
                u[NDP * node + 3] = w[0];
                u[NDP * node + 4] = w[1];
                u[NDP * node + 5] = w[2];
            }
            modes.push(u);
        }
        modes
    }

    /// The nodal drilling mode about `axis` at `node`: `θ_node = axis`, every
    /// other DOF zero.
    fn nodal_drilling_mode(node: usize, axis: [f64; 3]) -> [f64; Mitc3Plus::N_DOFS] {
        const NDP: usize = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        u[NDP * node + 3..NDP * node + 6].copy_from_slice(&axis);
        u
    }

    /// The Rayleigh quotient `uᵀKu / |u|²` of an element stiffness.
    fn rayleigh_quotient(k: &ElementStiffness, u: &[f64; Mitc3Plus::N_DOFS]) -> f64 {
        let ku = matvec(k, u);
        let utku: f64 = ku.iter().zip(u.iter()).map(|(a, b)| a * b).sum();
        let unorm2: f64 = u.iter().map(|x| x * x).sum();
        utku / unorm2
    }

    #[test]
    fn degenerate_element_has_no_spurious_zero_energy_modes() {
        // On a CURVED patch (non-parallel directors ⇒ the varying J is active),
        // the free element's kernel must be EXACTLY the 6 rigid-body modes and
        // nothing more — no spurious (hourglass) mechanism. The nodal drilling
        // rotations θ_i = V_i, which the degenerate strains read only through
        // θ_i × V_i and so annihilate, carry stiffness from the facet-normal
        // drilling stabilization (`crate::elements::shell_drilling`), so they
        // are not in the kernel.
        let mat = steel_like();
        let t = 0.05_f64;
        let nodes = UNIT_TRI;
        let directors = curved_directors();
        let thicknesses = [t; 3];
        let k = shell_element_stiffness_degenerate(&nodes, &directors, &thicknesses, &mat);
        let k_max = element_k_max(&k);
        // Kernel eigenvalues measure ~1e-16·k_max; the first non-rigid
        // eigenvalue (a drilling mode) ~9.4e-7·k_max, so 1e-9·k_max cleanly
        // separates them.
        let zero_tol = 1e-9 * k_max;

        // (A) Each of the 6 rigid modes is zero-energy (Rayleigh quotient ≈ 0).
        // This pins WHICH 6-dimensional subspace the kernel is.
        let modes = rigid_body_modes(&nodes);
        assert_eq!(modes.len(), 6, "expected 6 rigid-body modes");
        for (m, u) in modes.iter().enumerate() {
            let rq = rayleigh_quotient(&k, u);
            assert!(
                rq.abs() < zero_tol,
                "rigid-body mode {m} not zero-energy: uᵀKu/|u|² = {rq} (tol {zero_tol})",
            );
        }

        // (A') Each nodal drilling mode θ_i = V_i carries energy.
        for (node, &v) in directors.iter().enumerate() {
            let rq = rayleigh_quotient(&k, &nodal_drilling_mode(node, v));
            assert!(
                rq > zero_tol,
                "nodal drilling mode θ_{node} = V_{node} = {v:?} is zero-energy: \
                 uᵀKu/|u|² = {rq} (λ/k_max = {}, expected > 1e-9)",
                rq / k_max,
            );
        }

        // (B) EXACTLY 6 near-zero eigenvalues ⇒ the kernel is exactly the 6-dim
        // span of the rigid modes (≥6 because (A) gives 6 independent zero-energy
        // modes; =6 because no 7th eigenvalue is near zero), so there is NO
        // spurious zero mode.
        let mut eig = element_eigenvalues(&k);
        eig.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let n_zero = eig.iter().filter(|&&l| l.abs() < zero_tol).count();
        assert_eq!(
            n_zero, 6,
            "degenerate kernel dimension = {n_zero}, expected 6 (rigid body); spectrum = {eig:?}",
        );

        // (C) The first non-rigid eigenvalue (7th smallest) is STRICTLY positive
        // with a gap above the kernel — every mode outside the rigid modes
        // carries genuine stiffness.
        let first_positive = eig[6];
        assert!(
            first_positive > 1e-8 * k_max,
            "first non-rigid eigenvalue {first_positive} not strictly positive \
             (λ/k_max = {}, expected > 1e-8)",
            first_positive / k_max,
        );
    }

    #[test]
    fn every_shell_element_resists_a_nodal_drilling_rotation_about_its_facet_normal() {
        // Each of the five three-node shell elements, on a tilted flat facet with
        // normal n, gives the nodal drilling mode θ_i = n (everything else zero)
        // positive energy, and keeps its six rigid-body modes zero-energy. The
        // degenerate family is fed directors ∥ n. Per-mode Rayleigh quotients,
        // not a zero-eigenvalue count: flat MITC3+ (and the flat degenerate
        // family) carry an unrelated single-element eigenvalue at ~4.6e-9·k_max.
        let mat = steel_like();
        let t = 0.05_f64;
        let q = tilted_q_for_shell_tests();
        let rotate = |v: [f64; 3]| -> [f64; 3] {
            [
                q[0][0] * v[0] + q[0][1] * v[1] + q[0][2] * v[2],
                q[1][0] * v[0] + q[1][1] * v[1] + q[1][2] * v[2],
                q[2][0] * v[0] + q[2][1] * v[1] + q[2][2] * v[2],
            ]
        };
        let n = rotate([0.0, 0.0, 1.0]);
        let directors = [n; 3];
        let thicknesses = [t; 3];

        for (tri_name, tri) in [("UNIT_TRI", UNIT_TRI), ("DISTORTED_TRI", DISTORTED_TRI)] {
            let nodes = [rotate(tri[0]), rotate(tri[1]), rotate(tri[2])];
            for (kernel, k) in [
                ("bare MITC3", shell_element_stiffness(&nodes, t, &mat)),
                (
                    "MITC3+",
                    shell_element_stiffness_mitc3_plus(&nodes, t, &mat),
                ),
                (
                    "degenerate",
                    shell_element_stiffness_degenerate(&nodes, &directors, &thicknesses, &mat),
                ),
                (
                    "degenerate+ANS",
                    shell_element_stiffness_degenerate_ans(&nodes, &directors, &thicknesses, &mat),
                ),
                (
                    "degenerate+ANS+bubble",
                    shell_element_stiffness_degenerate_ans_bubble(
                        &nodes,
                        &directors,
                        &thicknesses,
                        &mat,
                    ),
                ),
            ] {
                let k_max = element_k_max(&k);
                for node in 0..Mitc3Plus::N_NODES {
                    let rq = rayleigh_quotient(&k, &nodal_drilling_mode(node, n));
                    assert!(
                        rq > 1e-9 * k_max,
                        "{kernel} on Q·{tri_name}: nodal drilling mode θ_{node} = n has \
                         uᵀKu/|u|² = {rq} (λ/k_max = {}), expected > 1e-9·k_max",
                        rq / k_max,
                    );
                }
                for (m, u) in rigid_body_modes(&nodes).iter().enumerate() {
                    let rq = rayleigh_quotient(&k, u);
                    assert!(
                        rq.abs() < 1e-9 * k_max,
                        "{kernel} on Q·{tri_name}: rigid-body mode {m} has uᵀKu/|u|² = {rq} \
                         (λ/k_max = {}), expected zero-energy",
                        rq / k_max,
                    );
                }
            }
        }
    }

    // --- Degenerate flat-reduction anchor (task 4068 steps 19/20) + the non-unit
    // constant-shear patch test. ---

    #[test]
    fn degenerate_flat_reduces_to_mitc3_plus_on_any_flat_triangle() {
        // With directors ∥ +z and uniform thickness, a flat facet's exact
        // covariant shear is (t/2)× the metric-carrying flat field, and membrane +
        // bending coincide too, so the degenerate K equals flat MITC3+'s at FP
        // round-off on any flat triangle. Literal `to_bits()` identity is
        // precluded by the differing (but exact) ζ-quadrature; 1e-9 relative is
        // the standard FE meaning of "reduces to flat".
        let mat = steel_like();
        let t = 0.05_f64;
        let directors = [[0.0, 0.0, 1.0]; 3]; // ∥ +z facet normal
        let thicknesses = [t; 3];
        let wide = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 1.5, 0.0]];
        let panel_cell = [[0.0, 0.0, 0.0], [0.055, 0.0, 0.0], [0.055, 0.05625, 0.0]];
        for nodes in [UNIT_TRI, DISTORTED_TRI, wide, panel_cell] {
            let k_deg = shell_element_stiffness_degenerate(&nodes, &directors, &thicknesses, &mat);
            let k_ref = shell_element_stiffness_mitc3_plus(&nodes, t, &mat);
            let k_max = element_k_max(&k_ref);

            let mut max_diff = 0.0_f64;
            for i in 0..Mitc3Plus::N_DOFS {
                for j in 0..Mitc3Plus::N_DOFS {
                    max_diff = max_diff.max((k_deg.get(i, j) - k_ref.get(i, j)).abs());
                }
            }
            assert!(
                max_diff < 1e-9 * k_max,
                "flat degenerate K differs from flat MITC3+ on {nodes:?} by {max_diff} \
                 (k_max {k_max}, rel {})",
                max_diff / k_max,
            );
        }
    }

    // --- Rotation-bubble activation signal (task 4065 step-1 RED) ---

    /// Step-1 RED: K_NB rotation-bubble coupling signal.
    ///
    /// Verifies that `shell_element_stiffness_degenerate_ans_bubble` (the ANS
    /// membrane + active rotation bubble entry point, task 4065):
    ///
    /// - (a) **FLAT fixture** (all directors ∥ +z): parallel-director short-circuit
    ///   forces K_NB = 0 → condensation is a no-op → K*_bubble = K_ans entry-wise
    ///   to ≤1e-12 (flat-inertness preserved bit-exactly).
    /// - (b) **CURVED fixture** (tilted directors, curved_directors()): K_NB ≠ 0 so
    ///   the Schur complement K* = K_NN − K_NB·K_BB⁻¹·K_BN strictly softens:
    ///   (i) K*_bubble is finite + symmetric (≤1e-9·k_max);
    ///   (ii) trace(K*_bubble) < trace(K_ans) by > 1e-9·trace(K_ans);
    ///   (iii) probe bending displacement u gives u^T K*_bubble u < u^T K_ans u.
    ///
    /// Achievability: K_BB SPD (degenerate_stiffness_core accumulates it) + K_NB ≠ 0
    /// (the ζ-independent coupling term in g_phi_b mixes through the curved J) →
    /// K* ≼ K_NN (Loewner) strictly.
    #[test]
    fn degenerate_ans_bubble_couples_on_curved_patch_and_is_inert_when_flat() {
        let mat = steel_like();
        let t = 0.05_f64;
        let thicknesses = [t; 3];

        // ── (a) Flat fixture: all directors ∥ +z ────────────────────────────────
        let dirs_flat = flat_patch_directors();
        let k_ans_flat =
            shell_element_stiffness_degenerate_ans(&UNIT_TRI, &dirs_flat, &thicknesses, &mat);
        let k_bubble_flat = shell_element_stiffness_degenerate_ans_bubble(
            &UNIT_TRI,
            &dirs_flat,
            &thicknesses,
            &mat,
        );
        let k_max_flat = element_k_max(&k_ans_flat).max(1.0);
        for i in 0..Mitc3Plus::N_DOFS {
            for j in 0..Mitc3Plus::N_DOFS {
                let diff = (k_bubble_flat.get(i, j) - k_ans_flat.get(i, j)).abs();
                assert!(
                    diff <= 1e-12 * k_max_flat,
                    "flat inertness: K_bubble[{i}][{j}] differs from K_ans by {diff} \
                     (k_max_flat={k_max_flat:.3e}, tol={:.3e})",
                    1e-12 * k_max_flat,
                );
            }
        }

        // ── (b) Curved fixture: non-parallel directors ──────────────────────────
        let dirs_curved = curved_directors();
        let k_ans_c =
            shell_element_stiffness_degenerate_ans(&UNIT_TRI, &dirs_curved, &thicknesses, &mat);
        let k_bubble_c = shell_element_stiffness_degenerate_ans_bubble(
            &UNIT_TRI,
            &dirs_curved,
            &thicknesses,
            &mat,
        );

        // (i) Finite and symmetric (≤1e-9·k_max).
        let k_max_c = element_k_max(&k_bubble_c).max(1.0);
        for i in 0..Mitc3Plus::N_DOFS {
            for j in 0..Mitc3Plus::N_DOFS {
                assert!(
                    k_bubble_c.get(i, j).is_finite(),
                    "curved bubble: K[{i}][{j}] not finite",
                );
                let asym = (k_bubble_c.get(i, j) - k_bubble_c.get(j, i)).abs();
                assert!(
                    asym < 1e-9 * k_max_c,
                    "curved bubble: asymmetry at ({i},{j}) = {asym:.3e} (tol {:.3e})",
                    1e-9 * k_max_c,
                );
            }
        }

        // (ii) Trace softening: trace(K*_bubble) < trace(K_ans) strictly by > 1e-9·trace.
        // Schur complement of SPD K_BB ⇒ K* ≼ K_NN when K_NB ≠ 0 (Loewner order).
        let trace_ans: f64 = (0..Mitc3Plus::N_DOFS)
            .map(|i| k_ans_c.get(i, i))
            .sum();
        let trace_bubble: f64 = (0..Mitc3Plus::N_DOFS)
            .map(|i| k_bubble_c.get(i, i))
            .sum();
        let margin = 1e-9 * trace_ans.abs();
        assert!(
            trace_bubble < trace_ans - margin,
            "bubble must soften: trace_bubble={trace_bubble:.6e}, trace_ans={trace_ans:.6e}, \
             margin={margin:.2e} — K_NB≠0 on curved patch ⇒ K* ≼ K_NN strictly",
        );

        // (iii) Probe bending displacement: u^T K*_bubble u < u^T K_ans u.
        // Pure θ_y at node 1 (x=1) — inextensional bending along x on the curved patch.
        const NDP: usize = Mitc3Plus::N_DOFS_PER_NODE;
        let mut u_probe = [0.0_f64; Mitc3Plus::N_DOFS];
        u_probe[NDP * 1 + 4] = 1.0; // θ_y = 1 at node 1

        let ku_ans = matvec(&k_ans_c, &u_probe);
        let ku_bubble = matvec(&k_bubble_c, &u_probe);
        let e_ans: f64 =
            0.5 * ku_ans.iter().zip(u_probe.iter()).map(|(a, b)| a * b).sum::<f64>();
        let e_bubble: f64 =
            0.5 * ku_bubble.iter().zip(u_probe.iter()).map(|(a, b)| a * b).sum::<f64>();
        assert!(
            e_bubble < e_ans,
            "probe bending: e_bubble={e_bubble:.6e} must be < e_ans={e_ans:.6e} \
             (bubble softens bending energy on the curved patch)",
        );
    }

    #[test]
    fn degenerate_transverse_shear_constant_state_patch_test_nonunit_triangle() {
        // On a NON-UNIT flat triangle, a uniform θ_y = α (w = 0) is a constant
        // physical transverse-shear state γ_xz = α, γ_yz = 0 — no membrane (u = 0)
        // and no bending (θ uniform ⇒ zero curvature). A physically-correct element
        // must reproduce the analytical constant-shear energy ½·α²·κ·G·t·A for ANY
        // triangle (A = mid-surface area); the degenerate element's exact covariant
        // kinematics + s3·m2 contravariant map deliver it. The flat kernels match
        // it too (tests/flat_shell_shear_locking.rs).
        let mat = steel_like();
        let t = 0.05_f64;
        let alpha = 0.003_f64;
        let nodes = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 1.5, 0.0]];
        let directors = [[0.0, 0.0, 1.0]; 3];
        let thicknesses = [t; 3];
        let k = shell_element_stiffness_degenerate(&nodes, &directors, &thicknesses, &mat);

        let mut u = [0.0_f64; Mitc3Plus::N_DOFS];
        for node in 0..Mitc3Plus::N_NODES {
            u[Mitc3Plus::N_DOFS_PER_NODE * node + 4] = alpha; // uniform θ_y
        }
        let ku = matvec(&k, &u);
        let u_k: f64 = 0.5 * ku.iter().zip(u.iter()).map(|(ki, ui)| ki * ui).sum::<f64>();

        let gmod = mat.shear_modulus();
        let kappa = 5.0_f64 / 6.0;
        let area = 1.5_f64; // ½·2·1.5, the mid-surface area of this triangle
        let u_analytical = 0.5 * alpha * alpha * kappa * gmod * t * area;
        let scale = u_analytical.abs().max(1.0);
        assert!(
            (u_k - u_analytical).abs() < 1e-9 * scale,
            "degenerate non-unit shear patch: U_K = {u_k}, U_analytical = \
             {u_analytical}, rel_err = {}",
            (u_k - u_analytical).abs() / scale,
        );
    }
}
