//! The structured pin-pin column mesh solver::buckling solves and its axial end load.

use reify_solver_elastic::apply_point_load;

/// Six-tet long-diagonal brick decomposition (same as euler_column_pin_pin.rs).
const TET_SPLITS: [[usize; 4]; 6] = [
    [0, 1, 2, 6],
    [0, 2, 3, 6],
    [0, 3, 7, 6],
    [0, 7, 4, 6],
    [0, 4, 5, 6],
    [0, 5, 1, 6],
];

/// A structured P1 tet mesh of the box `[0, lx] × [0, ly] × [0, lz]`, with the
/// column axis along Z.
pub(super) struct ColumnMesh {
    pub(super) nodes: Vec<[f64; 3]>,
    pub(super) tets: Vec<[usize; 4]>,
    /// Element counts `[nx, ny, nz]` along X, Y, Z.
    pub(super) counts: [usize; 3],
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
        let node_id = |i: usize, j: usize, k: usize| -> usize { k * nx1 * ny1 + j * nx1 + i };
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

    fn node_id(&self, i: usize, j: usize, k: usize) -> usize {
        let [nx, ny, _] = self.counts;
        k * (nx + 1) * (ny + 1) + j * (nx + 1) + i
    }

    /// Node ids of the cross-section layer `k` (`0..=nz`), `j` outer and `i` inner.
    pub(super) fn end_face_nodes(&self, k: usize) -> Vec<usize> {
        let [nx, ny, _] = self.counts;
        let mut layer = Vec::with_capacity((nx + 1) * (ny + 1));
        for j in 0..=ny {
            for i in 0..=nx {
                layer.push(self.node_id(i, j, k));
            }
        }
        layer
    }

    /// The load vector (`3 * nodes.len()` entries) of a compressive axial
    /// resultant `total_load` acting on the `z = lz` face, split equally over
    /// that face's nodes.
    pub(super) fn end_load(&self, total_load: f64) -> Vec<f64> {
        let [_, _, nz] = self.counts;
        let top_face = self.end_face_nodes(nz);
        let mut f = vec![0.0; 3 * self.nodes.len()];
        for &n in &top_face {
            apply_point_load(&mut f, n, [0.0, 0.0, -total_load / top_face.len() as f64]);
        }
        f
    }
}
