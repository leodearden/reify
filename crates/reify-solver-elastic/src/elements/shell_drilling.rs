//! Facet-normal drilling stabilization for the three-node shell elements: a
//! Hughes-Brezzi penalty tying each element's rotation about its own facet
//! normal to the membrane in-plane rotation, so no shell kernel leaves that
//! rotation without stiffness. The measured rationale for the penalty law is
//! the 2026-12-03 §Updates bullet of `docs/prds/v0_4/structural-analysis-shells.md`.

use crate::constitutive::IsotropicElastic;
use crate::elements::mitc3_plus::Mitc3Plus;

const N_DOFS: usize = Mitc3Plus::N_DOFS;
const N_DOFS_PER_NODE: usize = Mitc3Plus::N_DOFS_PER_NODE;
const N_NODES: usize = Mitc3Plus::N_NODES;

/// Per-node local offsets of the in-plane translations `(u_x, u_y)`.
const IN_PLANE: [usize; 2] = [0, 1];
/// Per-node local offset of the drilling rotation `θ_z`.
const DRILLING: usize = 5;

/// The scale `β` of the drilling penalty `γ = G·min(1, β·t²/A)`. Uncapped, the
/// element's drilling stiffness `γ·t·A = β·G·t³` follows its bending stiffness;
/// the cap is the classical Hughes-Brezzi `γ = G`.
pub(crate) const DRILLING_PENALTY_SCALE: f64 = 0.01;

/// Add the facet-frame matrix of `½·γ·t·∫_A (θ_z − ω)² dA` to `k_loc`.
///
/// `θ_z = Σ Nᵢ·θ_{z,i}` interpolates the local drilling DOFs `6i+5`, and
/// `ω = ½(∂u_y/∂x − ∂u_x/∂y)` is the constant in-plane rotation of the linear
/// membrane field. A rigid motion has `θ_z = ω`, so the six rigid modes stay
/// zero-energy, while a nodal rotation about the normal does not. Only local
/// `u_x`, `u_y` and `θ_z` rows and columns are written.
///
/// `dn` are the constant shape gradients in the facet frame, `area` the facet
/// area and `thickness` the section thickness. The integrals are exact:
/// `∫NᵢNⱼ dA = A(1+δᵢⱼ)/12` and `∫Nᵢ dA = A/3`.
pub(crate) fn accumulate_drilling_k(
    k_loc: &mut [[f64; N_DOFS]; N_DOFS],
    dn: &[[f64; 2]; N_NODES],
    area: f64,
    thickness: f64,
    material: &IsotropicElastic,
) {
    let relative_scale = (DRILLING_PENALTY_SCALE * thickness * thickness / area).min(1.0);
    let gt = material.shear_modulus() * relative_scale * thickness;

    // ω = b · u over the in-plane DOFs.
    let mut b = [0.0_f64; N_DOFS];
    for (node, grad) in dn.iter().enumerate() {
        b[N_DOFS_PER_NODE * node + IN_PLANE[0]] = -0.5 * grad[1];
        b[N_DOFS_PER_NODE * node + IN_PLANE[1]] = 0.5 * grad[0];
    }
    let in_plane_dofs =
        (0..N_NODES).flat_map(|node| IN_PLANE.map(|offset| N_DOFS_PER_NODE * node + offset));

    for i in 0..N_NODES {
        let theta_i = N_DOFS_PER_NODE * i + DRILLING;
        for j in 0..N_NODES {
            let shape_product = if i == j { area / 6.0 } else { area / 12.0 };
            k_loc[theta_i][N_DOFS_PER_NODE * j + DRILLING] += gt * shape_product;
        }
        for a in in_plane_dofs.clone() {
            let coupling = -gt * (area / 3.0) * b[a];
            k_loc[theta_i][a] += coupling;
            k_loc[a][theta_i] += coupling;
        }
    }
    for a in in_plane_dofs.clone() {
        for c in in_plane_dofs.clone() {
            k_loc[a][c] += gt * area * b[a] * b[c];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steel_like() -> IsotropicElastic {
        IsotropicElastic {
            youngs_modulus: 200.0e9,
            poisson_ratio: 0.3,
        }
    }

    /// A generic (non-right, non-isosceles) triangle in facet coordinates.
    const GENERIC_TRI: [[f64; 2]; 3] = [[0.0, 0.0], [1.3, 0.0], [0.4, 0.9]];
    const THICKNESS: f64 = 0.05;

    /// The P1 shape gradients and area of a facet-frame triangle.
    fn p1_gradients(xy: &[[f64; 2]; 3]) -> ([[f64; 2]; 3], f64) {
        let two_a = (xy[1][0] - xy[0][0]) * (xy[2][1] - xy[0][1])
            - (xy[2][0] - xy[0][0]) * (xy[1][1] - xy[0][1]);
        let mut dn = [[0.0_f64; 2]; 3];
        for (i, grad) in dn.iter_mut().enumerate() {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            *grad = [(xy[j][1] - xy[k][1]) / two_a, (xy[k][0] - xy[j][0]) / two_a];
        }
        (dn, 0.5 * two_a)
    }

    fn scaled(xy: &[[f64; 2]; 3], s: f64) -> [[f64; 2]; 3] {
        xy.map(|[x, y]| [s * x, s * y])
    }

    fn drilling_k(xy: &[[f64; 2]; 3]) -> [[f64; N_DOFS]; N_DOFS] {
        let (dn, area) = p1_gradients(xy);
        let mut k = [[0.0_f64; N_DOFS]; N_DOFS];
        accumulate_drilling_k(&mut k, &dn, area, THICKNESS, &steel_like());
        k
    }

    fn matvec(k: &[[f64; N_DOFS]; N_DOFS], u: &[f64; N_DOFS]) -> [f64; N_DOFS] {
        k.map(|row| row.iter().zip(u.iter()).map(|(a, b)| a * b).sum())
    }

    fn k_max(k: &[[f64; N_DOFS]; N_DOFS]) -> f64 {
        k.iter().flatten().fold(0.0_f64, |m, x| m.max(x.abs()))
    }

    /// The nodal field of `u_x = a0 + a1·x + a2·y`, `u_y = b0 + b1·x + b2·y`,
    /// with `θ_z = theta_z` at every node.
    fn linear_in_plane_field(
        xy: &[[f64; 2]; 3],
        a: [f64; 3],
        b: [f64; 3],
        theta_z: f64,
    ) -> [f64; N_DOFS] {
        let mut u = [0.0_f64; N_DOFS];
        for (node, &[x, y]) in xy.iter().enumerate() {
            let base = N_DOFS_PER_NODE * node;
            u[base + IN_PLANE[0]] = a[0] + a[1] * x + a[2] * y;
            u[base + IN_PLANE[1]] = b[0] + b[1] * x + b[2] * y;
            u[base + DRILLING] = theta_z;
        }
        u
    }

    fn assert_force_free(k: &[[f64; N_DOFS]; N_DOFS], u: &[f64; N_DOFS], case: &str) {
        let ku = matvec(k, u);
        let u_max = u.iter().fold(0.0_f64, |m, x| m.max(x.abs()));
        let tol = 1e-12 * k_max(k) * u_max;
        for (dof, f) in ku.iter().enumerate() {
            assert!(f.abs() <= tol, "{case}: (K·u)[{dof}] = {f}, tol {tol}");
        }
    }

    #[test]
    fn rigid_translations_and_in_plane_rotation_are_force_free() {
        let k = drilling_k(&GENERIC_TRI);
        for axis in 0..3 {
            let mut u = [0.0_f64; N_DOFS];
            for node in 0..N_NODES {
                u[N_DOFS_PER_NODE * node + axis] = 1.0;
            }
            assert_force_free(&k, &u, &format!("translation along local axis {axis}"));
        }
        let phi = 0.7;
        let rotation = linear_in_plane_field(&GENERIC_TRI, [0.0, 0.0, -phi], [0.0, phi, 0.0], phi);
        assert_force_free(&k, &rotation, "rigid in-plane rotation");
    }

    #[test]
    fn linear_in_plane_field_with_drilling_equal_to_its_rotation_is_force_free() {
        let k = drilling_k(&GENERIC_TRI);
        let (a, b) = ([0.3, -1.1, 0.8], [-0.2, 2.5, 0.4]);
        let omega = 0.5 * (b[1] - a[2]);
        let u = linear_in_plane_field(&GENERIC_TRI, a, b, omega);
        assert_force_free(&k, &u, "linear in-plane field with θ_z = ω");
    }

    #[test]
    fn transverse_and_bending_rows_and_columns_stay_zero() {
        let k = drilling_k(&GENERIC_TRI);
        for node in 0..N_NODES {
            for offset in [2, 3, 4] {
                let dof = N_DOFS_PER_NODE * node + offset;
                for (other, row) in k.iter().enumerate() {
                    assert_eq!(k[dof][other], 0.0, "K[{dof}][{other}] must be 0.0");
                    assert_eq!(row[dof], 0.0, "K[{other}][{dof}] must be 0.0");
                }
            }
        }
    }

    #[test]
    fn nodal_drilling_rotation_energy_matches_the_closed_form_below_and_at_the_cap() {
        let g = steel_like().shear_modulus();
        let t = THICKNESS;
        let large = GENERIC_TRI;
        let small = scaled(&GENERIC_TRI, 1e-3);
        let (_, large_area) = p1_gradients(&large);
        let (_, small_area) = p1_gradients(&small);
        assert!(large_area > DRILLING_PENALTY_SCALE * t * t);
        assert!(small_area < DRILLING_PENALTY_SCALE * t * t);

        for (case, xy, expected) in [
            (
                "uncapped",
                large,
                DRILLING_PENALTY_SCALE * g * t.powi(3) / 6.0,
            ),
            ("capped", small, g * t * small_area / 6.0),
        ] {
            let k = drilling_k(&xy);
            for node in 0..N_NODES {
                let mut u = [0.0_f64; N_DOFS];
                u[N_DOFS_PER_NODE * node + DRILLING] = 1.0;
                let utku: f64 = matvec(&k, &u)
                    .iter()
                    .zip(u.iter())
                    .map(|(a, b)| a * b)
                    .sum();
                assert!(
                    (utku - expected).abs() <= 1e-12 * expected,
                    "{case}: unit θ_z at node {node} gives uᵀKu = {utku}, expected γ·t·A/6 = \
                     {expected}"
                );
            }
        }
    }

    #[test]
    fn drilling_matrix_is_symmetric() {
        let k = drilling_k(&GENERIC_TRI);
        let tol = 1e-15 * k_max(&k);
        for (i, row) in k.iter().enumerate() {
            for (j, &k_ij) in row.iter().enumerate() {
                let k_ji = k[j][i];
                assert!(
                    (k_ij - k_ji).abs() <= tol,
                    "K[{i}][{j}] = {k_ij} vs K[{j}][{i}] = {k_ji}"
                );
            }
        }
    }
}
