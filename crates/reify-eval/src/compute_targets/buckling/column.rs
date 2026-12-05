//! The structured column mesh solver::buckling solves and its axial end load.

use reify_solver_elastic::apply_patch_resultant;

/// Six-tet long-diagonal brick decomposition (same as euler_column_pin_pin.rs).
const TET_SPLITS: [[usize; 4]; 6] = [
    [0, 1, 2, 6],
    [0, 2, 3, 6],
    [0, 3, 7, 6],
    [0, 7, 4, 6],
    [0, 4, 5, 6],
    [0, 5, 1, 6],
];

/// One of the two cross-section faces that close the column along Z.
#[derive(Clone, Copy)]
pub(super) enum ColumnEnd {
    /// The `z = 0` face.
    Bottom,
    /// The `z = lz` face.
    Top,
}

/// A structured P1 tet mesh of the box `[0, lx] × [0, ly] × [0, lz]`, with the
/// column axis along Z.
pub(super) struct ColumnMesh {
    nodes: Vec<[f64; 3]>,
    tets: Vec<[usize; 4]>,
    /// Element counts `[nx, ny, nz]` along X, Y, Z.
    counts: [usize; 3],
}

impl ColumnMesh {
    /// Mesh the box of size `extent` with `counts` hexahedral cells, each cut
    /// into six tets. Nodes are linearised `(k, j, i)` — matches
    /// euler_column_pin_pin.rs.
    pub(super) fn new(extent: [f64; 3], counts: [usize; 3]) -> Self {
        let [lx, ly, lz] = extent;
        let [nx, ny, nz] = counts;
        let nx1 = nx + 1;
        let ny1 = ny + 1;
        let nz1 = nz + 1;
        let node_id = |i: usize, j: usize, k: usize| Self::node_index(counts, i, j, k);
        let node_xyz = |i: usize, j: usize, k: usize| -> [f64; 3] {
            [
                i as f64 * lx / nx as f64,
                j as f64 * ly / ny as f64,
                k as f64 * lz / nz as f64,
            ]
        };

        let mut nodes = Vec::with_capacity(nx1 * ny1 * nz1);
        for k in 0..nz1 {
            for j in 0..ny1 {
                for i in 0..nx1 {
                    nodes.push(node_xyz(i, j, k));
                }
            }
        }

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

        Self {
            nodes,
            tets,
            counts,
        }
    }

    /// The one linearisation of grid position `(i, j, k)` into a node id, for a
    /// mesh of `[nx, ny, _]` cells: `i` fastest, then `j`, then `k`.
    fn node_index([nx, ny, _]: [usize; 3], i: usize, j: usize, k: usize) -> usize {
        k * (nx + 1) * (ny + 1) + j * (nx + 1) + i
    }

    pub(super) fn nodes(&self) -> &[[f64; 3]] {
        &self.nodes
    }

    pub(super) fn tets(&self) -> &[[usize; 4]] {
        &self.tets
    }

    /// The id of the node at the box corner `(0, 0, 0)`.
    pub(super) fn origin_node(&self) -> usize {
        Self::node_index(self.counts, 0, 0, 0)
    }

    /// Node ids of one end face, `j` outer and `i` inner.
    pub(super) fn end_face_nodes(&self, end: ColumnEnd) -> Vec<usize> {
        let [nx, ny, nz] = self.counts;
        let k = match end {
            ColumnEnd::Bottom => 0,
            ColumnEnd::Top => nz,
        };
        let mut layer = Vec::with_capacity((nx + 1) * (ny + 1));
        for j in 0..=ny {
            for i in 0..=nx {
                layer.push(Self::node_index(self.counts, i, j, k));
            }
        }
        layer
    }

    /// The load vector (`3 * nodes.len()` entries) of a compressive axial
    /// resultant `total_load` on the top end face: the uniform traction of that
    /// total over the face, as the consistent P1 nodal load, so the resultant
    /// and its line of action are exact.
    pub(super) fn end_load(&self, total_load: f64) -> Vec<f64> {
        let mut f = vec![0.0; 3 * self.nodes.len()];
        apply_patch_resultant(
            &mut f,
            &self.nodes,
            &self.tets,
            &self.end_face_nodes(ColumnEnd::Top),
            [0.0, 0.0, -total_load],
        );
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The consistent P1 load of a constant traction is `A_tri / 3` per vertex
    /// per incident triangle, and every top quad is split by one diagonal of
    /// the same direction. An interior node therefore gets `A_q / A` of the
    /// total and a non-corner edge node `A_q / (2 A)`, with `A_q = A / (nx ny)`.
    #[test]
    fn end_load_is_the_uniform_traction_of_the_total_load() {
        const EXTENT: [f64; 3] = [0.02, 0.03, 0.01];
        const TOTAL: f64 = 1000.0;
        let [lx, ly, lz] = EXTENT;
        let tol = 1e-9 * lx.max(ly).max(lz);

        for counts in [[8, 8, 2], [2, 2, 2]] {
            let [nx, ny, _] = counts;
            let mesh = ColumnMesh::new(EXTENT, counts);
            let f = mesh.end_load(TOTAL);

            assert_eq!(f.len(), 3 * mesh.nodes().len(), "counts {counts:?}");

            let on_boundary = |coord: f64, extent: f64| coord < tol || coord > extent - tol;
            let share = |n: usize| -f[3 * n + 2];
            let relative_error =
                |actual: f64, expected: f64| ((actual - expected) / expected).abs();

            let mut total_axial = 0.0;
            for (n, &[x, y, z]) in mesh.nodes().iter().enumerate() {
                assert_eq!(f[3 * n], 0.0, "counts {counts:?}: f_x at node {n}");
                assert_eq!(f[3 * n + 1], 0.0, "counts {counts:?}: f_y at node {n}");
                total_axial += f[3 * n + 2];

                if z < lz - tol {
                    assert_eq!(
                        f[3 * n + 2],
                        0.0,
                        "counts {counts:?}: node {n} below the top face carries load"
                    );
                    continue;
                }
                let boundary_coords = on_boundary(x, lx) as usize + on_boundary(y, ly) as usize;
                let expected = match boundary_coords {
                    0 => TOTAL / (nx * ny) as f64,
                    1 => TOTAL / (2 * nx * ny) as f64,
                    _ => continue, // corner shares depend on the split diagonal
                };
                assert!(
                    relative_error(share(n), expected) < 1e-12,
                    "counts {counts:?}: top-face node {n} at ({x}, {y}) carries {} of {TOTAL}, \
                     expected {expected}",
                    share(n),
                );
            }
            assert!(
                (total_axial + TOTAL).abs() < 1e-12 * TOTAL,
                "counts {counts:?}: sum of f_z is {total_axial}, expected {}",
                -TOTAL
            );
        }
    }

    /// Each end face is exactly the set of nodes on its plane, once each.
    #[test]
    fn end_faces_are_the_nodes_on_their_plane() {
        const EXTENT: [f64; 3] = [0.02, 0.03, 0.01];
        let lz = EXTENT[2];
        let tol = 1e-9 * lz;

        for counts in [[8, 8, 2], [2, 2, 2], [3, 2, 5]] {
            let [nx, ny, _] = counts;
            let mesh = ColumnMesh::new(EXTENT, counts);

            for (end, plane_z) in [(ColumnEnd::Bottom, 0.0), (ColumnEnd::Top, lz)] {
                let mut face = mesh.end_face_nodes(end);
                assert_eq!(face.len(), (nx + 1) * (ny + 1), "counts {counts:?}");
                face.sort_unstable();
                face.dedup();
                assert_eq!(
                    face.len(),
                    (nx + 1) * (ny + 1),
                    "counts {counts:?}: duplicates"
                );

                let on_plane: Vec<usize> = mesh
                    .nodes()
                    .iter()
                    .enumerate()
                    .filter(|(_, xyz)| (xyz[2] - plane_z).abs() < tol)
                    .map(|(n, _)| n)
                    .collect();
                assert_eq!(face, on_plane, "counts {counts:?}: face at z = {plane_z}");
            }
        }
    }

    /// The origin node sits at the box corner `(0, 0, 0)`.
    #[test]
    fn origin_node_is_the_box_corner() {
        let mesh = ColumnMesh::new([0.02, 0.03, 0.01], [3, 2, 5]);
        assert_eq!(mesh.nodes()[mesh.origin_node()], [0.0, 0.0, 0.0]);
    }
}
