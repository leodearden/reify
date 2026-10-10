//! The topological weld: OCCT's per-face triangulations and edge polygons
//! (`ffi::TopologyTessResult`) into one [`TessellatedBody`] whose faces share
//! nodes through their edges, never through a distance tolerance.

use reify_ir::{BoundaryTopology, EdgeKind, EdgePath, Mesh, TessellatedBody, TopologyInvariant};

use crate::ffi::ffi;

#[cfg(test)]
mod tests {
    use super::*;

    fn block(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> ffi::FaceTriangulationBlock {
        ffi::FaceTriangulationBlock {
            triangulated: true,
            positions: positions.iter().flatten().copied().collect(),
            triangles: triangles.iter().flatten().copied().collect(),
        }
    }

    fn polygon(face: u32, nodes: &[u32]) -> ffi::EdgePolygonBlock {
        ffi::EdgePolygonBlock {
            face,
            present: true,
            nodes: nodes.to_vec(),
        }
    }

    fn edge(
        kind: ffi::TopologyEdgeKind,
        first_vertex: u32,
        last_vertex: u32,
        polygons: Vec<ffi::EdgePolygonBlock>,
    ) -> ffi::TopologyEdgeRecord {
        ffi::TopologyEdgeRecord {
            kind,
            first_vertex,
            last_vertex,
            polygons,
        }
    }

    fn regular(
        first_vertex: u32,
        last_vertex: u32,
        face: u32,
        nodes: &[u32],
    ) -> ffi::TopologyEdgeRecord {
        edge(
            ffi::TopologyEdgeKind::Regular,
            first_vertex,
            last_vertex,
            vec![polygon(face, nodes)],
        )
    }

    fn one_solid(faces: &[u32]) -> Vec<ffi::SolidFaceList> {
        vec![ffi::SolidFaceList {
            faces: faces.to_vec(),
        }]
    }

    /// The rectangle [0,2]x[0,1] split at x=1 into two faces sharing edge 0
    /// (vertex 1 to vertex 4). Vertices: 0 (0,0), 1 (1,0), 2 (2,0), 3 (0,1),
    /// 4 (1,1), 5 (2,1).
    fn sheet() -> ffi::TopologyTessResult {
        ffi::TopologyTessResult {
            faces: vec![
                block(
                    &[
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [1.0, 0.5, 0.0],
                        [1.0, 1.0, 0.0],
                        [0.0, 1.0, 0.0],
                    ],
                    &[[0, 1, 2], [0, 2, 4], [4, 2, 3]],
                ),
                block(
                    &[
                        [1.0, 0.0, 0.0],
                        [2.0, 0.0, 0.0],
                        [2.0, 1.0, 0.0],
                        [1.0, 1.0, 0.0],
                        [1.0, 0.5, 0.0],
                    ],
                    &[[0, 1, 4], [4, 1, 2], [4, 2, 3]],
                ),
            ],
            edges: vec![
                edge(
                    ffi::TopologyEdgeKind::Regular,
                    1,
                    4,
                    vec![polygon(0, &[1, 2, 3]), polygon(1, &[0, 4, 3])],
                ),
                regular(0, 1, 0, &[0, 1]),
                regular(1, 2, 1, &[0, 1]),
                regular(2, 5, 1, &[1, 2]),
                regular(5, 4, 1, &[2, 3]),
                regular(4, 3, 0, &[3, 4]),
                regular(3, 0, 0, &[4, 0]),
            ],
            vertex_count: 6,
            solids: one_solid(&[0, 1]),
        }
    }

    /// An open tube: one periodic face, u in three steps around the unit
    /// circle, v from z=0 to z=1. Locals 0..=3 run round the bottom (3 is
    /// u=2π, the seam's far side of 0), 4..=7 round the top. Edge 0 is the
    /// seam (vertex 0 at the bottom to vertex 1 at the top), met on both
    /// sides; edges 1 and 2 are the closed bottom and top circles.
    fn tube() -> ffi::TopologyTessResult {
        let ring = |z: f32| {
            [0.0f32, 1.0, 2.0, 0.0].map(|step| {
                let u = step * std::f32::consts::TAU / 3.0;
                [u.cos(), u.sin(), z]
            })
        };
        let positions: Vec<[f32; 3]> = ring(0.0).into_iter().chain(ring(1.0)).collect();
        let triangles: Vec<[u32; 3]> = (0..3)
            .flat_map(|k| [[k, k + 1, k + 5], [k, k + 5, k + 4]])
            .collect();
        ffi::TopologyTessResult {
            faces: vec![block(&positions, &triangles)],
            edges: vec![
                edge(
                    ffi::TopologyEdgeKind::Seam,
                    0,
                    1,
                    vec![polygon(0, &[0, 4]), polygon(0, &[3, 7])],
                ),
                regular(0, 0, 0, &[0, 1, 2, 3]),
                regular(1, 1, 0, &[4, 5, 6, 7]),
            ],
            vertex_count: 2,
            solids: one_solid(&[0]),
        }
    }

    /// A quad patch whose top side collapses to a pole: locals 0..=2 along the
    /// rim (vertex 0 to vertex 1), locals 3..=5 three copies of the pole
    /// (vertex 2) on the degenerate edge 2. Two of the four triangles have
    /// two pole-copy corners.
    fn pole_patch() -> ffi::TopologyTessResult {
        ffi::TopologyTessResult {
            faces: vec![block(
                &[
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [2.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [1.0, 1.0, 0.0],
                ],
                &[[0, 1, 4], [0, 4, 3], [1, 2, 5], [1, 5, 4]],
            )],
            edges: vec![
                regular(0, 1, 0, &[0, 1, 2]),
                regular(1, 2, 0, &[2, 5]),
                edge(
                    ffi::TopologyEdgeKind::Degenerate,
                    2,
                    2,
                    vec![polygon(0, &[3, 4, 5])],
                ),
                regular(2, 0, 0, &[3, 0]),
            ],
            vertex_count: 3,
            solids: one_solid(&[0]),
        }
    }

    fn faces_touching(body: &TessellatedBody, node: u32) -> Vec<u32> {
        let mut faces: Vec<u32> = body
            .mesh
            .indices
            .chunks_exact(3)
            .zip(&body.topology.face_of_triangle)
            .filter(|(corners, _)| corners.contains(&node))
            .map(|(_, &face)| face)
            .collect();
        faces.sort_unstable();
        faces.dedup();
        faces
    }

    #[test]
    fn shared_edge_welds_two_faces() {
        let body = weld(sheet()).expect("sheet welds");

        assert_eq!(body.mesh.vertices.len() / 3, 7);
        assert_eq!(body.mesh.indices.len() / 3, 6);
        assert!(body.mesh.normals.is_none());
        assert_eq!(body.topology.face_of_triangle, vec![0, 0, 0, 1, 1, 1]);
        assert_eq!(body.topology.solids, vec![vec![0, 1]]);

        let shared = &body.topology.edges[0];
        assert_eq!(shared.kind, EdgeKind::Regular);
        assert_eq!(shared.faces, vec![0, 1]);
        assert_eq!(shared.nodes.len(), 3);
        assert_eq!(faces_touching(&body, shared.nodes[1]), vec![0, 1]);

        let mut vertex_nodes = body.topology.vertices.clone();
        vertex_nodes.sort_unstable();
        vertex_nodes.dedup();
        assert_eq!(vertex_nodes.len(), 6);
        assert_eq!(body.topology.validate(&body.mesh), Ok(()));
    }

    #[test]
    fn both_sides_of_a_seam_bind_to_one_path() {
        let body = weld(tube()).expect("tube welds");

        let seam = &body.topology.edges[0];
        assert_eq!(seam.kind, EdgeKind::Seam);
        assert_eq!(seam.faces, vec![0]);
        assert_eq!(
            seam.nodes,
            vec![body.topology.vertices[0], body.topology.vertices[1]]
        );
        assert_eq!(body.mesh.vertices.len() / 3, 6);
        assert_eq!(body.mesh.indices.len() / 3, 6);

        let bottom = &body.topology.edges[1].nodes;
        assert_eq!(bottom.len(), 4);
        assert_eq!(bottom[0], bottom[3]);
        assert_eq!(body.topology.validate(&body.mesh), Ok(()));
    }

    #[test]
    fn degenerate_edge_collapses_to_its_vertex_and_drops_collapsed_triangles() {
        let body = weld(pole_patch()).expect("pole patch welds");

        let pole = &body.topology.edges[2];
        assert_eq!(pole.kind, EdgeKind::Degenerate);
        assert_eq!(pole.nodes, vec![body.topology.vertices[2]]);
        assert_eq!(body.mesh.vertices.len() / 3, 4);
        assert_eq!(body.mesh.indices.len() / 3, 2);
        assert_eq!(body.topology.face_of_triangle, vec![0, 0]);
        assert_eq!(body.topology.validate(&body.mesh), Ok(()));
    }

    fn weld_error(raw: ffi::TopologyTessResult) -> TopologyInvariant {
        match weld(raw) {
            Ok(body) => panic!("expected a producer error, got {:?}", body.topology),
            Err(invariant) => invariant,
        }
    }

    #[test]
    fn untriangulated_face_is_named() {
        let mut raw = sheet();
        raw.faces[1] = ffi::FaceTriangulationBlock {
            triangulated: false,
            positions: vec![],
            triangles: vec![],
        };
        assert_eq!(
            weld_error(raw),
            TopologyInvariant::FaceNotTriangulated { face: 1 }
        );
    }

    #[test]
    fn edge_without_polygons_is_named() {
        let mut raw = sheet();
        raw.edges[1].polygons.clear();
        assert_eq!(weld_error(raw), TopologyInvariant::EdgeOnNoFace { edge: 1 });
    }

    #[test]
    fn missing_polygon_names_edge_and_face() {
        let mut raw = sheet();
        raw.edges[0].polygons[1].present = false;
        raw.edges[0].polygons[1].nodes.clear();
        assert_eq!(
            weld_error(raw),
            TopologyInvariant::EdgePolygonMissing { edge: 0, face: 1 }
        );
    }

    #[test]
    fn polygons_of_one_edge_must_agree_on_node_count() {
        let mut raw = sheet();
        raw.edges[0].polygons[1].nodes = vec![0, 3];
        assert_eq!(
            weld_error(raw),
            TopologyInvariant::EdgePolygonNodeCount {
                edge: 0,
                face: 1,
                expected_nodes: 3,
                found_nodes: 2,
            }
        );

        let mut raw = sheet();
        raw.edges[1].polygons[0].nodes = vec![0];
        assert_eq!(
            weld_error(raw),
            TopologyInvariant::EdgePolygonNodeCount {
                edge: 1,
                face: 0,
                expected_nodes: 2,
                found_nodes: 1,
            }
        );
    }

    #[test]
    fn face_local_node_out_of_range_is_named() {
        let mut raw = sheet();
        raw.edges[1].polygons[0].nodes = vec![0, 9];
        assert_eq!(
            weld_error(raw),
            TopologyInvariant::FaceNodeOutOfRange {
                face: 0,
                face_node: 9,
                node_count: 5,
            }
        );

        let mut raw = sheet();
        raw.faces[0].triangles[0] = 7;
        assert_eq!(
            weld_error(raw),
            TopologyInvariant::FaceNodeOutOfRange {
                face: 0,
                face_node: 7,
                node_count: 5,
            }
        );
    }

    /// Edge 0's path is allocated in path order (vertex 1's node 0, interior
    /// node 1, vertex 4's node 2), so face 0's local 2 is bound to node 1
    /// when edge 1 then tries to end there at vertex 1's node 0.
    #[test]
    fn local_node_bound_to_two_nodes_is_named() {
        let mut raw = sheet();
        raw.edges[1].polygons[0].nodes = vec![0, 2];
        assert_eq!(
            weld_error(raw),
            TopologyInvariant::NodeClaimedTwice {
                face: 0,
                face_node: 2,
                first: 1,
                second: 0,
            }
        );
    }

    #[test]
    fn vertex_ordinal_out_of_range_is_named() {
        let mut raw = sheet();
        raw.edges[1].last_vertex = 6;
        assert_eq!(
            weld_error(raw),
            TopologyInvariant::VertexOrdinalOutOfRange {
                edge: 1,
                vertex: 6,
                vertex_count: 6,
            }
        );
    }

    #[test]
    fn vertex_no_edge_reaches_is_named() {
        let mut raw = sheet();
        raw.vertex_count = 7;
        assert_eq!(
            weld_error(raw),
            TopologyInvariant::VertexWithoutNode { vertex: 6 }
        );
    }
}
